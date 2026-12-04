//! Layonara API 2: `ctx.hak:upload`, a hak's tile files sent to a service
//! that keeps what it lacks (plan, batches, commit), against a stub of
//! that service.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use mg_core::{ResRef, ResType};
use mg_module::Module;
use mg_plugin::net::{Request, Response, Transport};
use mg_plugin::{Answer, Host, Input, Level, Network, Plugin, Question, SignIns, run_command};
use serde_json::{Value as Json, json};

const BASE: &str = "https://builders.example.org/api/v1/builder";

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn reply(status: u16, body: Json) -> Result<Response, String> {
    Ok(Response {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.to_string().into_bytes(),
    })
}

/// One record of a batch, read back as the service does.
#[derive(Debug, Clone)]
struct Record {
    name: String,
    sha256: String,
    bytes: Vec<u8>,
}

fn records(body: &[u8]) -> Vec<Record> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let n = body[at] as usize;
        let name = String::from_utf8(body[at + 1..at + 1 + n].to_vec()).unwrap();
        at += 1 + n;
        let sha256 = hex(&body[at..at + 32]);
        let len = u64::from_be_bytes(body[at + 32..at + 40].try_into().unwrap()) as usize;
        at += 40;
        let bytes = body[at..at + len].to_vec();
        at += len;
        assert_eq!(hex(&mg_core::sha256::sha256(&bytes)), sha256, "{name}: its SHA-256");
        out.push(Record { name, sha256, bytes });
    }
    assert_eq!(at, body.len(), "framed to the end");
    out
}

/// An answer the service gives instead: status, headers, body.
type Canned = (u16, Vec<(String, String)>, Json);

/// The service: what it has staged (by SHA-256), and how it answers.
#[derive(Default)]
struct Service {
    seen: Mutex<Vec<Request>>,
    staged: Mutex<BTreeSet<String>>,
    /// Plan answers `present`.
    present: bool,
    /// The plan's `limits.batch_bytes`.
    batch_bytes: Option<u64>,
    /// After this many batches, the next ones get no answer (the connection gone).
    cut_after: Mutex<Option<usize>>,
    batches: Mutex<usize>,
    /// The next request to this route gets this answer instead.
    refuse: Mutex<BTreeMap<&'static str, Canned>>,
    /// Batches that fail with no answer before one goes through.
    flaky: Mutex<usize>,
    /// The commit forgets what was staged, once (it expired meanwhile).
    forget_once: Mutex<bool>,
}

impl Service {
    fn route(url: &str) -> &'static str {
        match url.strip_prefix(BASE) {
            Some("/tiles/plan") => "plan",
            Some("/tiles/blobs") => "blobs",
            Some("/tiles/commit") => "commit",
            _ => "other",
        }
    }

    fn files_of(body: &Json) -> Vec<(String, Json)> {
        let mut out = Vec::new();
        for g in ["files", "library", "skies"] {
            for f in body.get(g).and_then(Json::as_array).into_iter().flatten() {
                out.push((g.to_string(), f.clone()));
            }
        }
        out
    }

    fn missing(&self, body: &Json) -> Vec<Json> {
        let staged = self.staged.lock().unwrap();
        (Service::files_of(body).into_iter())
            .filter(|(_, f)| !staged.contains(f["sha256"].as_str().unwrap()))
            .map(|(g, f)| json!({ "file": f["file"], "group": g }))
            .collect()
    }
}

impl Transport for Service {
    fn send(&self, r: &Request) -> Result<Response, String> {
        self.seen.lock().unwrap().push(r.clone());
        let route = Service::route(&r.url);
        if let Some((status, headers, body)) = self.refuse.lock().unwrap().remove(route) {
            let mut out = reply(status, body)?;
            out.headers.extend(headers);
            return Ok(out);
        }
        match route {
            "plan" => {
                let body: Json = serde_json::from_slice(&r.body).unwrap();
                let missing = if self.present { Vec::new() } else { self.missing(&body) };
                let mut limits = json!({ "file_bytes": 33554432, "staged_bytes": 0,
                    "staged_cap": 1073741824u64, "uploads_left_today": 2147483648u64 });
                limits["batch_bytes"] = json!(self.batch_bytes.unwrap_or(50331648));
                reply(
                    200,
                    json!({ "name": body["name"], "present": self.present, "needed": missing.len(),
                            "missing": missing, "warnings": ["2 files are in the live haks already"],
                            "limits": limits }),
                )
            }
            "blobs" => {
                assert!(
                    r.headers.contains(&("Content-Type".into(), "application/octet-stream".into()))
                );
                {
                    let mut flaky = self.flaky.lock().unwrap();
                    if *flaky > 0 {
                        *flaky -= 1;
                        return Err("the connection was reset".into());
                    }
                }
                let mut n = self.batches.lock().unwrap();
                if self.cut_after.lock().unwrap().is_some_and(|c| *n >= c) {
                    return Err("the connection was reset".into());
                }
                *n += 1;
                let recs = records(&r.body);
                let mut staged = self.staged.lock().unwrap();
                let already = recs.iter().filter(|x| staged.contains(&x.sha256)).count();
                staged.extend(recs.iter().map(|x| x.sha256.clone()));
                reply(200, json!({ "stored": recs.len() - already, "already": already }))
            }
            "commit" => {
                let body: Json = serde_json::from_slice(&r.body).unwrap();
                if std::mem::take(&mut *self.forget_once.lock().unwrap()) {
                    self.staged.lock().unwrap().clear();
                }
                let missing = self.missing(&body);
                if !missing.is_empty() {
                    return reply(
                        409,
                        json!({ "detail": "files aren't staged", "missing": missing }),
                    );
                }
                let n = Service::files_of(&body).len();
                reply(
                    200,
                    json!({ "user": "mg-alice", "name": body["name"], "reconnect": true, "files": n,
                            "sent": n, "tilesets": [body["name"]], "warnings": ["a warning"],
                            "expires_in": 3600 }),
                )
            }
            _ => reply(404, json!({ "detail": "Not Found" })),
        }
    }
}

struct UpHost {
    network: Network,
    dir: PathBuf,
    yes: bool,
    asked: RefCell<Vec<String>>,
    log: RefCell<Vec<String>>,
    progress: RefCell<usize>,
    cancel_after_progress: Option<usize>,
}

impl Host for UpHost {
    fn log(&self, _: Level, text: &str) {
        self.log.borrow_mut().push(text.to_string());
    }

    fn progress(&self, _: usize, _: usize, _: &str) {
        *self.progress.borrow_mut() += 1;
    }

    fn cancelled(&self) -> bool {
        self.cancel_after_progress.is_some_and(|n| *self.progress.borrow() >= n)
    }

    fn ask(&self, q: &Question) -> Option<Answer> {
        if let Question::Confirm(text) = q {
            self.asked.borrow_mut().push(text.clone());
        }
        Some(if self.yes { Answer::Yes } else { Answer::No })
    }

    fn network(&self) -> Option<Network> {
        Some(self.network.clone())
    }

    fn hak_dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
}

/// A plugin whose command `up` sends the tiles of `vdtest` (and the
/// library, where `library` is set), and logs what it was told.
fn plugin(dir: &Path, level: &str, library: bool) -> Plugin {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("plugin.cfg"),
        format!(
            "[plugin]\nid = \"t.up\"\nname = \"Up\"\nversion = \"1\"\napi = \"0.10\"\n\
             layonara_api = \"{level}\"\nlicense = \"MIT\"\n\n[network]\nhosts = \"builders.example.org\"\n\n\
             [signin]\nid = \"svc\"\nissuer = \"https://auth.example.org/o/\"\n\
             client = \"up\"\nscopes = \"openid\"\n\n\
             [command]\nid = \"up\"\ntitle = \"Up\"\n"
        ),
    )
    .unwrap();
    let library = if library { "library = 'ls_textures'," } else { "" };
    std::fs::write(
        dir.join("main.luau"),
        format!(
            "local mg = require('@moonglow')\n\
             mg.command('up', function(ctx)\n\
               ctx.log:info('has ' .. tostring(ctx.hak:has('vdtest')) .. ' ' .. tostring(ctx.hak:has('nothere')))\n\
               local got = ctx.hak:upload({{ name = 'vdtest', haks = {{ files = 'vdtest', {library} }},\n\
                 plan = '{BASE}/tiles/plan', blobs = '{BASE}/tiles/blobs', commit = '{BASE}/tiles/commit',\n\
                 signin = 'svc' }})\n\
               ctx.log:info(`present {{tostring(got.present)}} files {{got.files}} uploaded {{got.uploaded}} skipped {{got.skipped}} bytes {{got.bytes}}`)\n\
               if got.commit then ctx.log:info(`commit {{got.commit.name}} reconnect {{tostring(got.commit.reconnect)}}`) end\n\
               for _, w in got.warnings do ctx.log:info('warning: ' .. w) end\n\
             end)\n"
        ),
    )
    .unwrap();
    Plugin::load(dir).unwrap()
}

fn module() -> Module {
    let mut m = Module::new();
    m.set_info(&mg_gff::Gff::new(*b"IFO ")).unwrap();
    m
}

/// A file's bytes, not all alike.
fn bytes_of(seed: usize, n: usize) -> Vec<u8> {
    (0..n).map(|i| ((i * 31 + seed * 7 + i / 253) % 256) as u8).collect()
}

/// A hak of these files (`name.ext`, bytes).
fn write_hak(path: &Path, files: &[(&str, Vec<u8>)]) {
    let mut w = mg_erf::ErfWriter::new(*b"HAK ");
    for (name, data) in files {
        let (stem, ext) = name.split_once('.').unwrap();
        let resref = ResRef::from_str(stem).unwrap();
        w.add(resref, ResType::from_extension(ext).unwrap(), data.clone()).unwrap();
    }
    std::fs::write(path, w.to_bytes().unwrap()).unwrap();
}

/// The tileset's hak: four tile files and one that is not (a script).
fn tiles() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("vdtest.set", bytes_of(1, 2210)),
        ("vdtest_a01.mdl", bytes_of(2, 5000)),
        ("vdtest_a01.wok", bytes_of(3, 3000)),
        ("tdm01_grass.dds", bytes_of(4, 7000)),
        ("readme.nss", b"void main() {}".to_vec()),
    ]
}

fn setup(name: &str, service: Service) -> (PathBuf, Arc<Service>) {
    let root = mg_testkit::scratch_dir(&format!("plugin-upload-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("hak")).unwrap();
    write_hak(&root.join("hak/vdtest.hak"), &tiles());
    (root, Arc::new(service))
}

fn host(service: &Arc<Service>, root: &Path) -> UpHost {
    let sign_ins = Arc::new(SignIns::in_memory());
    let decl = plugin(&root.join("decl"), "2", false).manifest.signins[0].clone();
    sign_ins.hold(&mg_plugin::signin::account("t.up", &decl), "alice", "TOKEN");
    UpHost {
        network: Network::new(service.clone(), sign_ins),
        dir: root.join("hak"),
        yes: true,
        asked: RefCell::default(),
        log: RefCell::default(),
        progress: RefCell::default(),
        cancel_after_progress: None,
    }
}

fn run(p: &Plugin, h: UpHost) -> (Result<(), String>, Rc<UpHost>) {
    let h = Rc::new(h);
    let r = run_command(p, "up", Input::new(module(), None), h.clone());
    (r.map(|_| ()).map_err(|e| e.to_string()), h)
}

fn logged(h: &UpHost, part: &str) -> bool {
    h.log.borrow().iter().any(|l| l.contains(part))
}

fn routes(s: &Service) -> Vec<&'static str> {
    s.seen.lock().unwrap().iter().map(|r| Service::route(&r.url)).collect()
}

/// A tileset dev has already: planned, and nothing else sent.
#[test]
fn a_tileset_dev_has_sends_nothing() {
    let (root, s) = setup("present", Service { present: true, ..Service::default() });
    let p = plugin(&root.join("plugin"), "2", false);
    let (r, h) = run(&p, host(&s, &root));
    r.unwrap();
    assert_eq!(routes(&s), ["plan"]);
    assert!(logged(&h, "has true false"));
    assert!(logged(&h, "present true files 4 uploaded 0 skipped 4 bytes 0"), "{:?}", h.log);
    assert_eq!(h.asked.borrow().len(), 1);
    assert!(h.asked.borrow()[0].contains("tile files of vdtest.hak"), "{:?}", h.asked);
}

/// The plan lists every tile file with its SHA-256, git blob id and size;
/// what is missing goes in framed batches, then the commit.
#[test]
fn missing_files_are_sent_in_batches_and_committed() {
    let (root, s) = setup("batches", Service { batch_bytes: Some(9_000), ..Service::default() });
    s.staged.lock().unwrap().insert(hex(&mg_core::sha256::sha256(&tiles()[3].1)));
    let p = plugin(&root.join("plugin"), "2", false);
    let (r, h) = run(&p, host(&s, &root));
    r.unwrap();
    assert_eq!(routes(&s), ["plan", "blobs", "blobs", "commit"], "8,250 bytes a batch");
    let seen = s.seen.lock().unwrap();
    let plan: Json = serde_json::from_slice(&seen[0].body).unwrap();
    assert!(seen[0].headers.contains(&("Authorization".into(), "Bearer TOKEN".into())));
    assert_eq!(plan["name"], "vdtest");
    let files = plan["files"].as_array().unwrap();
    assert_eq!(files.len(), 4, "the script is no tile file");
    for (name, data) in tiles().into_iter().take(4) {
        let f = files.iter().find(|f| f["file"] == name).unwrap();
        assert_eq!(f["bytes"], data.len());
        assert_eq!(f["sha256"], hex(&mg_core::sha256::sha256(&data)));
        let mut git = format!("blob {}\0", data.len()).into_bytes();
        git.extend_from_slice(&data);
        assert_eq!(f["git"], hex(&mg_core::sha1::sha1(&git)));
    }
    let sent: Vec<Record> = seen[1..3].iter().flat_map(|r| records(&r.body)).collect();
    let names: Vec<&str> = sent.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["vdtest.set", "vdtest_a01.mdl", "vdtest_a01.wok"]);
    assert_eq!(sent[1].bytes, tiles()[1].1);
    assert!(seen[1..3].iter().all(|r| r.body.len() <= 8_250));
    assert_eq!(seen[3].body, seen[0].body, "the commit's body is the plan's");
    assert!(logged(&h, "present false files 4 uploaded 3 skipped 1 bytes"), "{:?}", h.log);
    assert!(logged(&h, "commit vdtest reconnect true"));
    assert!(logged(&h, "warning: a warning") && logged(&h, "warning: 2 files are in the live"));
    assert!(*h.progress.borrow() > 0, "the progress is shown");
}

/// The library goes as its own group, and is sent where it is missing.
#[test]
fn the_library_is_a_group_of_its_own() {
    let (root, s) = setup("library", Service::default());
    write_hak(&root.join("hak/ls_textures.hak"), &[("ls_grass01.dds", bytes_of(9, 900))]);
    let p = plugin(&root.join("plugin"), "2", true);
    let (r, h) = run(&p, host(&s, &root));
    r.unwrap();
    let seen = s.seen.lock().unwrap();
    let plan: Json = serde_json::from_slice(&seen[0].body).unwrap();
    assert_eq!(plan["library"][0]["file"], "ls_grass01.dds");
    assert!(records(&seen[1].body).iter().any(|r| r.name == "ls_grass01.dds"));
    assert!(h.asked.borrow()[0].contains("vdtest.hak and ls_textures.hak"), "{:?}", h.asked);
}

/// Cut off after a batch: the next run plans again and sends only the rest.
#[test]
fn an_upload_cut_short_goes_on_from_where_it_stopped() {
    let (root, s) = setup("resume", Service { batch_bytes: Some(6_000), ..Service::default() });
    *s.cut_after.lock().unwrap() = Some(1);
    let p = plugin(&root.join("plugin"), "2", false);
    let (r, _) = run(&p, host(&s, &root));
    let e = r.unwrap_err();
    assert!(e.contains("stopped at") && e.contains("run it again"), "{e}");
    assert!(e.contains("the connection was reset"), "{e}");
    let staged = s.staged.lock().unwrap().len();
    assert!(staged > 0 && staged < 4, "{staged}");
    let before = s.seen.lock().unwrap().len();
    *s.cut_after.lock().unwrap() = None;
    let (r, h) = run(&p, host(&s, &root));
    r.unwrap();
    let seen = s.seen.lock().unwrap();
    let again: Vec<String> = (seen[before..].iter())
        .filter(|r| Service::route(&r.url) == "blobs")
        .flat_map(|r| records(&r.body))
        .map(|r| r.name)
        .collect();
    assert_eq!(again.len(), 4 - staged, "only what was left: {again:?}");
    assert!(logged(&h, &format!("uploaded {}", 4 - staged)), "{:?}", h.log);
}

/// A network error is tried again; a commit that finds files gone plans
/// and sends them once more.
#[test]
fn a_batch_is_tried_again_and_a_commit_s_missing_files_sent_again() {
    let (root, s) = setup("retry", Service::default());
    *s.flaky.lock().unwrap() = 2;
    *s.forget_once.lock().unwrap() = true;
    let p = plugin(&root.join("plugin"), "2", false);
    let (r, h) = run(&p, host(&s, &root));
    r.unwrap();
    assert_eq!(
        routes(&s),
        ["plan", "blobs", "blobs", "blobs", "commit", "plan", "blobs", "commit"],
        "{:?}",
        h.log
    );
}

/// A file over 32 MB stops the upload before anything is sent, naming it.
#[test]
fn a_file_over_32_mb_stops_it_before_anything_is_sent() {
    let (root, s) = setup("big", Service::default());
    let mut files = tiles();
    files.push(("vdtest_big.tga", vec![1u8; (32 << 20) + 1]));
    write_hak(&root.join("hak/vdtest.hak"), &files);
    let p = plugin(&root.join("plugin"), "2", false);
    let (r, _) = run(&p, host(&s, &root));
    let e = r.unwrap_err();
    assert!(
        e.contains("vdtest_big.tga (32.0 MB, in vdtest.hak)") && e.contains("nothing was sent"),
        "{e}"
    );
    assert!(s.seen.lock().unwrap().is_empty());
}

/// Cancel stops it.
#[test]
fn cancel_stops_it() {
    let (root, s) = setup("cancel", Service { batch_bytes: Some(6_000), ..Service::default() });
    let p = plugin(&root.join("plugin"), "2", false);
    let mut h = host(&s, &root);
    h.cancel_after_progress = Some(3);
    let (r, _) = run(&p, h);
    assert!(r.unwrap_err().contains("canceled"));
    let routes = routes(&s);
    assert!(routes.contains(&"blobs") && !routes.contains(&"commit"), "{routes:?}");
}

/// The service's refusals, as the plugin's helpers say them.
#[test]
fn refusals_say_what_the_service_said() {
    let cases: [(&str, Canned, &str); 5] = [
        // (No refresh token here: refreshing it says so.)
        ("plan", (401, vec![], json!({ "detail": "no" })), "not signed in to auth.example.org"),
        (
            "blobs",
            (
                429,
                vec![("retry-after".into(), "120".into())],
                json!({ "detail": "Too many tile uploads today." }),
            ),
            "Too many tile uploads today. (try again in 120 s)",
        ),
        (
            "blobs",
            (507, vec![], json!({ "detail": "Your staged tile files would be 1,100 MB." })),
            "would be 1,100 MB",
        ),
        (
            "commit",
            (409, vec![], json!({ "detail": "vdtest.set is also in your other tiles on dev." })),
            "also in your other tiles",
        ),
        (
            "plan",
            (422, vec![], json!({ "detail": "vdtest: a .2da can't be tried" })),
            "the plan was refused: vdtest: a .2da",
        ),
    ];
    for (i, (route, canned, says)) in cases.into_iter().enumerate() {
        let status = canned.0;
        let (root, s) = setup(&format!("refused-{i}"), Service::default());
        s.refuse.lock().unwrap().insert(route, canned);
        let p = plugin(&root.join("plugin"), "2", false);
        let (r, _) = run(&p, host(&s, &root));
        let e = r.unwrap_err();
        assert!(e.contains(says), "{route} {status}: {e}");
    }
}

/// A plugin written for Layonara API 1 has no upload; nor does one the
/// user doesn't allow.
#[test]
fn it_needs_layonara_api_2_and_the_user_s_leave() {
    let (root, s) = setup("level", Service::default());
    let p = plugin(&root.join("plugin"), "1", false);
    let (r, _) = run(&p, host(&s, &root));
    let e = r.unwrap_err();
    assert!(e.contains("ctx.hak:has is Layonara API 2"), "{e}");
    let p = plugin(&root.join("two"), "2", false);
    let mut h = host(&s, &root);
    h.yes = false;
    let (r, _) = run(&p, h);
    let e = r.unwrap_err();
    assert!(e.contains("not allowed") || e.contains("did not allow"), "{e}");
    assert!(s.seen.lock().unwrap().is_empty());
}
