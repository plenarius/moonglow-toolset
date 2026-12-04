//! `ctx.hak:upload` (Layonara API 2): the tile files of haks in the
//! user's hak folder sent to a service that keeps what it lacks, in three
//! steps: a plan (the files' names, SHA-256s, git blob ids and sizes;
//! the service answers which it lacks), batches of those files, and a
//! commit. The haks are read from disk entry by entry, never into the
//! plugin's memory; a batch cut short is sent again by the next upload,
//! whose plan no longer asks for what arrived.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use mg_core::sha1::Sha1;
use mg_core::sha256::Sha256;
use mg_resman::{Container, ErfContainer, ResKey};
use mlua::{Lua, Table};
use serde_json::{Value as Json, json};

use crate::net::{Network, Request, Response, STREAM_IDLE, Upload, network, reach};
use crate::runtime::{Shared, fail};
use crate::{Answer, Question};

/// The largest file sent.
pub const MAX_UPLOAD_FILE: u64 = 32 << 20;
/// The most bytes a batch has, its framing included.
pub const MAX_BATCH: u64 = 44 << 20;
/// The most requests one upload makes (apart from the job's own).
pub const MAX_UPLOAD_REQUESTS: usize = 200;
/// The tries a batch has on a network error.
const TRIES: usize = 3;
/// The file types a tile file has.
const TILE_TYPES: [&str; 12] =
    ["mdl", "wok", "pwk", "dwk", "set", "tga", "dds", "plt", "txi", "shd", "mtr", "2da"];

/// Whether a file of a hak is a tile file the service takes: `a-z 0-9 _`,
/// up to 16, and a tile file's type.
pub(crate) fn is_tile_file(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else { return false };
    (1..=16).contains(&stem.len())
        && stem.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && TILE_TYPES.contains(&ext)
}

/// What was asked for.
struct Spec {
    name: String,
    /// Each group with its hak, by the group's name.
    haks: Vec<(String, String)>,
    plan: String,
    blobs: String,
    commit: String,
    signin: Option<String>,
}

fn spec_of(spec: &Table) -> mlua::Result<Spec> {
    let what = "ctx.hak:upload{ name, haks, plan, blobs, commit }";
    let text = |key: &str| -> mlua::Result<String> {
        match spec.get::<Option<String>>(key)? {
            Some(t) => Ok(t),
            None => fail(format!("{what}: its {key}")),
        }
    };
    let name = text("name")?;
    if name.is_empty()
        || name.len() > 16
        || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return fail(format!("{what}: {name:?} is not a name (a-z, 0-9 and _, at most 16)"));
    }
    let Some(given) = spec.get::<Option<Table>>("haks")? else {
        return fail(format!("{what}: its haks ({{ files = \"hak\" }})"));
    };
    let mut haks = Vec::new();
    for pair in given.pairs::<String, String>() {
        let (group, hak) = pair?;
        if group.is_empty()
            || group.len() > 16
            || !group.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        {
            return fail(format!("{what}: {group:?} is not a group's name (a-z and _)"));
        }
        haks.push((group, crate::files::hak_name(&hak)?));
    }
    if haks.is_empty() {
        return fail(format!("{what}: haks names no hak"));
    }
    haks.sort();
    Ok(Spec {
        name,
        haks,
        plan: text("plan")?,
        blobs: text("blobs")?,
        commit: text("commit")?,
        signin: spec.get("signin")?,
    })
}

/// A tile file of a hak, as the plan lists it.
#[derive(Debug, Clone)]
struct Listed {
    group: String,
    /// Its hak, in [`Read::haks`].
    hak: usize,
    key: ResKey,
    file: String,
    sha256: [u8; 32],
    git: String,
    bytes: u64,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn mb(n: u64) -> String {
    format!("{:.1}", n as f64 / (1u64 << 20) as f64)
}

/// A file's git blob id: the SHA-1 of `blob <size>\0` and its bytes.
pub(crate) fn git_blob_id(bytes: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(format!("blob {}\0", bytes.len()).as_bytes());
    h.update(bytes);
    hex(&h.finish())
}

/// The haks open, and their tile files.
struct Read {
    haks: Vec<(String, ErfContainer)>,
    files: Vec<Listed>,
}

/// Lists the haks' tile files with their SHA-256s, git blob ids and sizes,
/// each read from the file once; a file over [`MAX_UPLOAD_FILE`] is an error,
/// before anything is sent.
fn list(sh: &Shared, spec: &Spec, paths: &[std::path::PathBuf]) -> mlua::Result<Read> {
    let mut read = Read { haks: Vec::new(), files: Vec::new() };
    let mut keys = Vec::new();
    for ((group, hak), path) in spec.haks.iter().zip(paths) {
        let erf = ErfContainer::open(path).or_else(fail)?;
        for (key, size) in erf.index() {
            let file = format!("{}.{}", key.resref.to_lowercase(), key.restype);
            if is_tile_file(&file) {
                keys.push((group.clone(), read.haks.len(), *key, file, *size));
            }
        }
        read.haks.push((hak.clone(), erf));
    }
    let big: Vec<String> = (keys.iter())
        .filter(|k| k.4 > MAX_UPLOAD_FILE)
        .map(|k| format!("{} ({} MB, in {}.hak)", k.3, mb(k.4), read.haks[k.1].0))
        .collect();
    if !big.is_empty() {
        return fail(format!(
            "{} {} over the {} MB a file may be: nothing was sent",
            big.join(", "),
            if big.len() == 1 { "is" } else { "are" },
            MAX_UPLOAD_FILE >> 20
        ));
    }
    let n = keys.len();
    for (i, (group, hak, key, file, _)) in keys.into_iter().enumerate() {
        if sh.stopped() {
            return fail("canceled");
        }
        if i % 16 == 0 {
            let note = format!("Reading {}.hak: {i} of {n} files", read.haks[hak].0);
            sh.host.progress(i, n, &note);
        }
        let bytes = read.haks[hak].1.read(&key).or_else(|e| fail(format!("{file}: {e}")))?;
        if bytes.len() as u64 > MAX_UPLOAD_FILE {
            return fail(format!("{file} is over {} MB: nothing was sent", MAX_UPLOAD_FILE >> 20));
        }
        let mut sha = Sha256::new();
        sha.update(&bytes);
        read.files.push(Listed {
            group,
            hak,
            key,
            file,
            sha256: sha.finish(),
            git: git_blob_id(&bytes),
            bytes: bytes.len() as u64,
        });
    }
    Ok(read)
}

/// The plan's and the commit's body: the name, and each group's files.
fn body_of(spec: &Spec, read: &Read) -> Vec<u8> {
    let mut body = serde_json::Map::new();
    body.insert("name".into(), json!(spec.name));
    for (group, _) in &spec.haks {
        let files: Vec<Json> = (read.files.iter())
            .filter(|f| f.group == *group)
            .map(|f| json!({ "file": f.file, "sha256": hex(&f.sha256), "git": f.git, "bytes": f.bytes }))
            .collect();
        body.insert(group.clone(), Json::Array(files));
    }
    Json::Object(body).to_string().into_bytes()
}

/// The requests of one upload: its own count, and the sign-in's token.
struct Calls<'a> {
    sh: &'a Shared,
    net: &'a Network,
    signin: Option<crate::SigninDecl>,
    sent: Cell<usize>,
    refreshed: Cell<bool>,
}

/// How a request ended, short of an answer.
enum Gone {
    /// No answer (the network): what happened, and the bytes it sent.
    Cut(String),
    /// The job's error (canceled, a limit).
    Stop(mlua::Error),
}

impl Calls<'_> {
    fn request(&self, url: &str, kind: &str, body: Vec<u8>) -> mlua::Result<Request> {
        let n = self.sent.get() + 1;
        if n > MAX_UPLOAD_REQUESTS {
            return fail(format!("an upload makes at most {MAX_UPLOAD_REQUESTS} requests"));
        }
        self.sent.set(n);
        let mut headers = vec![("Content-Type".to_string(), kind.to_string())];
        if let Some(decl) = &self.signin {
            let token = crate::signin::bearer(self.sh, self.net, decl, self.refreshed.get())?;
            headers.push(("Authorization".into(), format!("Bearer {token}")));
        }
        Ok(Request { method: "POST".into(), url: url.to_string(), headers, body })
    }

    /// Sends a request on a thread of its own, showing the progress of a
    /// large body (`shown`: what the note says, the bytes before it and in
    /// all), and stops on Cancel or [`STREAM_IDLE`] without a byte.
    fn send(&self, request: Request, shown: Option<(&str, u64, u64)>) -> Result<Response, Gone> {
        let progress = Arc::new(Upload::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let transport = self.net.transport.clone();
        let p = progress.clone();
        let len = request.body.len() as u64;
        std::thread::spawn(move || {
            let _ = tx.send(transport.upload(&request, &p));
        });
        let stop = |why: String| {
            progress.stop.store(true, Ordering::Relaxed);
            Gone::Stop(mlua::Error::RuntimeError(why))
        };
        let mut last = (0u64, Instant::now());
        let mut shown_mb = u64::MAX;
        loop {
            let sent = progress.sent.load(Ordering::Relaxed);
            if sent != last.0 {
                last = (sent, Instant::now());
            }
            if let Some((note, before, total)) = shown {
                let done = before + sent;
                if done >> 20 != shown_mb {
                    shown_mb = done >> 20;
                    let text = format!("{note}: {} of {} MB", done >> 20, mb(total));
                    self.sh.host.progress((done >> 10) as usize, (total >> 10) as usize, &text);
                }
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(r)) => return Ok(r),
                Ok(Err(e)) => return Err(Gone::Cut(e)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if self.sh.stopped() => {
                    return Err(stop("canceled".into()));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if sent < len && last.1.elapsed() > STREAM_IDLE =>
                {
                    return Err(Gone::Cut(format!(
                        "no byte went in {} seconds",
                        STREAM_IDLE.as_secs()
                    )));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Gone::Cut("the request failed".into()));
                }
            }
        }
    }

    /// Sends a JSON body, the token refreshed once if it is refused; a
    /// network error is the job's error.
    fn json(&self, url: &str, body: &[u8]) -> mlua::Result<(Response, Json)> {
        loop {
            let request = self.request(url, "application/json", body.to_vec())?;
            let r = match self.send(request, None) {
                Ok(r) => r,
                Err(Gone::Stop(e)) => return Err(e),
                Err(Gone::Cut(why)) => {
                    return fail(format!("the service could not be reached ({why})"));
                }
            };
            if self.again(&r) {
                continue;
            }
            let data = serde_json::from_slice(&r.body).unwrap_or(Json::Null);
            return Ok((r, data));
        }
    }

    /// Whether to send again with a refreshed token: a first 401.
    fn again(&self, r: &Response) -> bool {
        if r.status == 401 && self.signin.is_some() && !self.refreshed.get() {
            self.refreshed.set(true);
            return true;
        }
        false
    }
}

/// A refusal as a sentence, as the service gives it: its `detail`, and
/// when to try again (429).
fn refusal(r: &Response, data: &Json) -> String {
    if r.status == 401 {
        return "your sign-in was refused: sign in again".into();
    }
    let detail = match data.get("detail").and_then(Json::as_str) {
        Some(d) if !d.is_empty() => d.to_string(),
        _ => format!("the service answered {}", r.status),
    };
    match r.header("retry-after") {
        Some(after) if r.status == 429 => format!("{detail} (try again in {after} s)"),
        _ => detail,
    }
}

/// The plan's answer, as far as it is needed.
struct Plan {
    present: bool,
    /// The files to send, in its order.
    missing: Vec<usize>,
    warnings: Vec<String>,
    batch: u64,
}

fn plan(calls: &Calls, spec: &Spec, read: &Read, body: &[u8]) -> mlua::Result<Plan> {
    let (r, data) = calls.json(&spec.plan, body)?;
    if !(200..300).contains(&r.status) {
        return fail(format!("the plan was refused: {}", refusal(&r, &data)));
    }
    let warnings = (data.get("warnings").and_then(Json::as_array).into_iter().flatten())
        .filter_map(|w| w.as_str().map(String::from))
        .collect();
    let Some(present) = data.get("present").and_then(Json::as_bool) else {
        return fail(format!("the plan's answer has no present (it answered {})", r.status));
    };
    let mut missing = Vec::new();
    for m in data.get("missing").and_then(Json::as_array).into_iter().flatten() {
        let file = m.get("file").and_then(Json::as_str).unwrap_or_default();
        let group = m.get("group").and_then(Json::as_str).unwrap_or_default();
        let Some(i) = read.files.iter().position(|f| f.file == file && f.group == group) else {
            return fail(format!("the service asks for {file} ({group}), which the haks lack"));
        };
        if !missing.contains(&i) {
            missing.push(i);
        }
    }
    let limits = data.get("limits");
    let limit = |key: &str| limits.and_then(|l| l.get(key)).and_then(Json::as_u64);
    let bytes: u64 = missing.iter().map(|&i| read.files[i].bytes).sum();
    if let Some(left) = limit("uploads_left_today")
        && bytes > left
    {
        return fail(format!(
            "{}: its files to send are {} MB, and the service takes {} MB more of yours today: \
             try again tomorrow",
            spec.name,
            mb(bytes),
            mb(left)
        ));
    }
    if let (Some(staged), Some(cap)) = (limit("staged_bytes"), limit("staged_cap"))
        && staged + bytes > cap
    {
        return fail(format!(
            "{}: your staged tile files would be {} MB, more than the {} MB you may stage: \
             release your trial on dev (its files go) or wait for older uploads to expire",
            spec.name,
            mb(staged + bytes),
            mb(cap)
        ));
    }
    // (A margin under the service's batch: 44 of its 48 MB.)
    let batch = limit("batch_bytes").map_or(MAX_BATCH, |b| MAX_BATCH.min(b / 12 * 11));
    Ok(Plan { present, missing, warnings, batch })
}

/// One file's record of a batch: `<name length u8><name><sha256><length
/// u64 big-endian><bytes>`.
pub(crate) fn record(out: &mut Vec<u8>, file: &str, sha256: &[u8; 32], bytes: &[u8]) {
    out.push(file.len() as u8);
    out.extend_from_slice(file.as_bytes());
    out.extend_from_slice(sha256);
    out.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    out.extend_from_slice(bytes);
}

fn record_len(f: &Listed) -> u64 {
    1 + f.file.len() as u64 + 32 + 8 + f.bytes
}

/// The files to send, in batches of at most `most` bytes.
fn batches(read: &Read, missing: &[usize], most: u64) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut size = 0;
    for &i in missing {
        let n = record_len(&read.files[i]);
        match out.last_mut() {
            Some(b) if size + n <= most => b.push(i),
            _ => {
                out.push(vec![i]);
                size = 0;
            }
        }
        size += n;
    }
    out
}

/// Sends the plan's files, batch by batch: the bytes sent.
fn send_files(calls: &Calls, spec: &Spec, read: &Read, p: &Plan) -> mlua::Result<u64> {
    let total: u64 = p.missing.iter().map(|&i| record_len(&read.files[i])).sum();
    let note = format!("Sending {}'s tile files", spec.name);
    let mut done = 0u64;
    for batch in batches(read, &p.missing, p.batch) {
        if calls.sh.stopped() {
            return fail("canceled");
        }
        let mut body = Vec::new();
        for &i in &batch {
            let f = &read.files[i];
            let (hak, erf) = &read.haks[f.hak];
            let bytes = erf.read(&f.key).or_else(|e| fail(format!("{}: {e}", f.file)))?;
            let mut sha = Sha256::new();
            sha.update(&bytes);
            if sha.finish() != f.sha256 {
                return fail(format!("{hak}.hak changed while it was sent: run it again"));
            }
            record(&mut body, &f.file, &f.sha256, &bytes);
        }
        let len = body.len() as u64;
        let mut tries = 0;
        loop {
            let request = calls.request(&spec.blobs, "application/octet-stream", body.clone())?;
            let why = match calls.send(request, Some((&note, done, total))) {
                Ok(r) if (200..300).contains(&r.status) => break,
                Ok(r) if calls.again(&r) => continue,
                Ok(r) if matches!(r.status, 502..=504) => {
                    format!("the service answered {}", r.status)
                }
                Ok(r) => {
                    let data = serde_json::from_slice(&r.body).unwrap_or(Json::Null);
                    return fail(format!("the files were refused: {}", refusal(&r, &data)));
                }
                Err(Gone::Stop(e)) => return Err(e),
                Err(Gone::Cut(why)) => why,
            };
            tries += 1;
            if tries >= TRIES {
                return fail(format!(
                    "sending {}'s tile files stopped at {} of {} MB ({why}): run it again to go \
                     on from there",
                    spec.name,
                    mb(done),
                    mb(total)
                ));
            }
            // (A short wait before the next try.)
            let until = Instant::now() + Duration::from_secs(2 * tries as u64);
            while Instant::now() < until {
                if calls.sh.stopped() {
                    return fail("canceled");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        done += len;
    }
    Ok(done)
}

/// `ctx.hak:upload{ name, haks, plan, blobs, commit, signin }`:
/// `{ present, files, uploaded, skipped, bytes, warnings, commit }`.
pub(crate) fn upload(lua: &Lua, sh: &Rc<Shared>, spec: &Table) -> mlua::Result<Table> {
    crate::layonara::at_least(&sh.net.layonara_api, "2", "ctx.hak:upload")?;
    let net = network(sh, "ctx.hak:upload")?;
    let spec = spec_of(spec)?;
    let signin = match &spec.signin {
        Some(id) => Some(sh.net.signin(id)?.clone()),
        None => None,
    };
    let Some(dir) = sh.host.hak_dir() else {
        return fail("ctx.hak:upload: there is no hak folder here");
    };
    let mut paths = Vec::new();
    for (_, hak) in &spec.haks {
        if (sh.haks.borrow().iter()).any(|h| h.name == *hak && !h.files.is_empty()) {
            return fail(format!(
                "ctx.hak:upload: {hak}: a job sends a hak's files before it puts resources into it"
            ));
        }
        let Some(path) = hak_path(sh, &dir, hak) else {
            return fail(format!("{hak}.hak is not in your hak folder"));
        };
        paths.push(path);
    }
    for url in [&spec.plan, &spec.blobs, &spec.commit] {
        reach(sh, &net, url, &sh.net.hosts)?;
    }
    let new: Vec<&String> = (spec.haks.iter().map(|(_, h)| h))
        .filter(|h| !sh.net.upload_leave.borrow().contains(*h))
        .collect();
    if !new.is_empty() {
        let host = crate::net::Url::parse(&spec.plan).map(|u| u.host).unwrap_or_default();
        let names: Vec<String> = new.iter().map(|h| format!("{h}.hak")).collect();
        let text = format!(
            "{} wants to send the tile files of {} from your hak folder to {host} (those it \
             doesn't have yet). Allow it?",
            sh.who,
            names.join(" and ")
        );
        if sh.host.ask(&Question::Confirm(text)) != Some(Answer::Yes) {
            return fail(format!("sending the files of {} was not allowed", names.join(", ")));
        }
        sh.net.upload_leave.borrow_mut().extend(new.into_iter().cloned());
    }
    let read = list(sh, &spec, &paths)?;
    if read.files.is_empty() {
        return fail(format!("{} has no tile files", names_of(&spec)));
    }
    let calls = Calls { sh, net: &net, signin, sent: Cell::new(0), refreshed: Cell::new(false) };
    let body = body_of(&spec, &read);
    let out = lua.create_table()?;
    out.set("files", read.files.len())?;
    let mut uploaded = std::collections::BTreeSet::new();
    let mut bytes = 0;
    let mut warnings = Vec::new();
    // (A commit refused for files no longer staged: planned and sent once more.)
    for round in 0..2 {
        let p = plan(&calls, &spec, &read, &body)?;
        warnings.extend(p.warnings.iter().cloned());
        if p.present {
            out.set("present", true)?;
            break;
        }
        bytes += send_files(&calls, &spec, &read, &p)?;
        uploaded.extend(p.missing.iter().copied());
        let (r, data) = calls.json(&spec.commit, &body)?;
        if (200..300).contains(&r.status) {
            for w in data.get("warnings").and_then(Json::as_array).into_iter().flatten() {
                warnings.extend(w.as_str().map(String::from));
            }
            let text = serde_json::to_string(&data).unwrap_or_default();
            out.set("commit", crate::json::decode(lua, &text)?)?;
            out.set("present", false)?;
            break;
        }
        let missing = data.get("missing").and_then(Json::as_array).is_some_and(|m| !m.is_empty());
        if r.status == 409 && missing && round == 0 {
            continue;
        }
        return fail(format!("the commit was refused: {}", refusal(&r, &data)));
    }
    out.set("uploaded", uploaded.len())?;
    out.set("skipped", read.files.len() - uploaded.len())?;
    out.set("bytes", bytes)?;
    out.set("warnings", lua.create_sequence_from(warnings)?)?;
    Ok(out)
}

fn names_of(spec: &Spec) -> String {
    let names: Vec<String> = spec.haks.iter().map(|(_, h)| format!("{h}.hak")).collect();
    names.join(", ")
}

/// The hak's file: the one this job downloaded, else the hak folder's;
/// `None` where there is none.
pub(crate) fn hak_path(
    sh: &Shared,
    dir: &std::path::Path,
    hak: &str,
) -> Option<std::path::PathBuf> {
    let this_job = (sh.haks.borrow().iter()).find(|h| h.name == hak).and_then(|h| h.whole.clone());
    let path = this_job.unwrap_or_else(|| dir.join(format!("{hak}.hak")));
    path.is_file().then_some(path)
}

/// `ctx.hak:has(hak)`: whether the hak is in the user's hak folder.
pub(crate) fn has(sh: &Shared, hak: &str) -> mlua::Result<bool> {
    crate::layonara::at_least(&sh.net.layonara_api, "2", "ctx.hak:has")?;
    let hak = crate::files::hak_name(hak)?;
    Ok(sh.host.hak_dir().is_some_and(|dir| hak_path(sh, &dir, &hak).is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_file_is_named_as_the_service_takes_it() {
        for ok in ["vd.set", "vd_a01.mdl", "lstex_grass01.dds", "skyboxes.2da", "a.mtr"] {
            assert!(is_tile_file(ok), "{ok}");
        }
        for no in ["vd.ncs", "Vd.set", "vd-a.mdl", ".set", "abcdefghijklmnopq.mdl", "vd", "a.b.c"] {
            assert!(!is_tile_file(no), "{no}");
        }
    }

    /// Git's own: `printf 'hello\n' | git hash-object --stdin`.
    #[test]
    fn a_git_blob_id_is_git_s() {
        assert_eq!(git_blob_id(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a");
        assert_eq!(git_blob_id(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
    }

    #[test]
    fn a_refusal_says_the_service_s_detail() {
        let r = |status: u16, headers: Vec<(String, String)>| Response {
            status,
            headers,
            body: Vec::new(),
        };
        let d = json!({ "detail": "Too many." });
        let after = vec![("retry-after".to_string(), "60".to_string())];
        assert_eq!(refusal(&r(429, after), &d), "Too many. (try again in 60 s)");
        assert_eq!(refusal(&r(507, vec![]), &d), "Too many.");
        assert_eq!(refusal(&r(503, vec![]), &Json::Null), "the service answered 503");
        assert!(refusal(&r(401, vec![]), &d).contains("sign in again"));
    }

    #[test]
    fn a_record_is_framed_as_the_contract_says() {
        let mut out = Vec::new();
        record(&mut out, "a.set", &[7; 32], b"xyz");
        let mut want = vec![5u8];
        want.extend_from_slice(b"a.set");
        want.extend_from_slice(&[7; 32]);
        want.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 3]);
        want.extend_from_slice(b"xyz");
        assert_eq!(out, want);
    }
}
