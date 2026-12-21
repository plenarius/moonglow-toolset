//! Help › Report a Problem… (the Layonara build's): opens Layonara's report
//! form in the browser with what Moonglow knows filled in. The website
//! signs the builder in and files the report, so no key lives here.

use crate::{Level, Moonglow, Tab};

/// The report form.
const FORM: &str = "https://www.layonara.com/editor/report";
/// The most `context` takes, encoded: the oldest log lines go first.
const MAX_CONTEXT: usize = 6000;
/// How many of the log's last lines are sent, and how long each may be.
const LOG_LINES: usize = 40;
const LINE_CHARS: usize = 300;

/// What a report says of this Moonglow.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Facts {
    pub version: String,
    pub commit: Option<String>,
    pub os: String,
    pub module: Option<String>,
    pub open: Option<String>,
    /// The log's last lines, oldest first.
    pub log: Vec<String>,
}

impl Facts {
    /// What the window has now.
    pub(crate) fn of(app: &Moonglow) -> Facts {
        let module = app.ws.as_ref().map(|ws| {
            let name = ws.module.info().ok().and_then(|info| {
                info.root
                    .locstring("Mod_Name")?
                    .text_in(
                        mg_core::Language::ENGLISH,
                        mg_core::Gender::Male,
                        crate::text::game_codepage(),
                    )
                    .map(|t| t.into_owned())
            });
            // (The file's name alone: a path says who the builder is.)
            let file = app
                .module_path()
                .and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()));
            match (name, file) {
                (Some(n), Some(f)) => format!("{n} ({f})"),
                (Some(n), None) => n,
                (None, Some(f)) => f,
                (None, None) => "(new module)".into(),
            }
        });
        let open = app.front_tab().and_then(|tab| match tab {
            Tab::Area(area) | Tab::AreaProperties(area) => {
                Some(format!("area {}", area.to_lowercase()))
            }
            Tab::Instance { area, .. } => {
                Some(format!("an object of area {}", area.to_lowercase()))
            }
            Tab::Blueprint(key) => Some(format!("blueprint {key}")),
            Tab::Script(key)
            | Tab::Nui(key)
            | Tab::NuiSource(key)
            | Tab::Gff(key)
            | Tab::Dialog(key)
            | Tab::Resource(key) => Some(key.to_string()),
            Tab::ResourceCopy { key, .. } | Tab::ModelCopy { key, .. } => Some(key.to_string()),
            _ => None,
        });
        let entries = &app.log.entries;
        let log = (entries.len().saturating_sub(LOG_LINES)..entries.len())
            .map(|i| {
                let mark = match entries[i].0 {
                    Level::Info => "",
                    Level::Warning => "warning: ",
                    Level::Error => "error: ",
                };
                let line = app.log.shown(i);
                let line = match app.log.times.get(i) {
                    Some(at) => line.replacen(at, &format!("{at} {mark}"), 1),
                    None => format!("{mark}{line}"),
                };
                line.trim_end().to_string()
            })
            .collect();
        Facts {
            version: mg_core::release::version().to_string(),
            commit: option_env!("MOONGLOW_COMMIT").filter(|c| !c.is_empty()).map(str::to_string),
            os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            module,
            open,
            log,
        }
    }

    /// The `context` text, the log trimmed (oldest first) to `budget`
    /// encoded bytes, home folders written `~`.
    fn context(&self, home: Option<&str>, budget: usize) -> String {
        let mut head = format!("Moonglow: {}", self.version);
        if let Some(c) = &self.commit {
            head += &format!(" ({c})");
        }
        head += &format!("\nOS: {}", self.os);
        head += &format!("\nModule: {}", self.module.as_deref().unwrap_or("none open"));
        if let Some(open) = &self.open {
            head += &format!("\nOpen: {open}");
        }
        let lines: Vec<String> = self
            .log
            .iter()
            .map(|l| {
                let l = match home {
                    Some(h) if h.len() > 1 => l.replace(h, "~"),
                    _ => l.clone(),
                };
                match l.char_indices().nth(LINE_CHARS) {
                    Some((at, _)) => format!("{}…", &l[..at]),
                    None => l,
                }
            })
            .collect();
        for skip in 0..=lines.len() {
            let mut text = head.clone();
            if skip < lines.len() {
                text += "\n\nLast log lines:\n";
                text += &lines[skip..].join("\n");
            }
            if encode(&text).len() <= budget || skip == lines.len() {
                return text;
            }
        }
        head
    }

    /// The report form's address.
    pub(crate) fn url(&self, home: Option<&str>) -> String {
        format!("{FORM}?area=moonglow&title=&context={}", encode(&self.context(home, MAX_CONTEXT)))
    }
}

/// Percent-encodes all but RFC 3986's unreserved characters.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// The user's home folder, as log lines write it.
fn home() -> Option<String> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var(var).ok().filter(|h| !h.is_empty())
}

/// Opens the form in the system's browser.
pub(crate) fn open(app: &mut Moonglow, ctx: &egui::Context) {
    let url = Facts::of(app).url(home().as_deref());
    ctx.open_url(egui::OpenUrl::new_tab(&url));
    app.log.info("Opened Layonara's report form in your browser");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(log: Vec<String>) -> Facts {
        Facts {
            version: "5.32.0-layonara.4".into(),
            commit: Some("abc1234".into()),
            os: "linux x86_64".into(),
            module: Some("Layonara (layonara.mod)".into()),
            open: Some("area mosscrypt002".into()),
            log,
        }
    }

    /// Undoes [`encode`], to read back what was sent.
    fn decode(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    fn context_of(url: &str) -> String {
        decode(url.split("&context=").nth(1).unwrap())
    }

    #[test]
    fn the_url_is_the_forms_with_the_facts() {
        let url = facts(vec![
            "14:03:27 error: Could not read /home/kim/mods/x.mod: bad".into(),
            "14:03:28 Saved & done?".into(),
        ])
        .url(Some("/home/kim"));
        assert!(
            url.starts_with("https://www.layonara.com/editor/report?area=moonglow&title=&context=")
        );
        assert_eq!(url.matches('?').count(), 1);
        assert_eq!(url.matches('&').count(), 2, "& in the text is encoded");
        assert_eq!(
            context_of(&url),
            "Moonglow: 5.32.0-layonara.4 (abc1234)\nOS: linux x86_64\n\
             Module: Layonara (layonara.mod)\nOpen: area mosscrypt002\n\n\
             Last log lines:\n14:03:27 error: Could not read ~/mods/x.mod: bad\n\
             14:03:28 Saved & done?"
        );
    }

    #[test]
    fn a_long_log_is_cut_from_its_oldest_lines() {
        let log: Vec<String> = (0..40).map(|i| format!("{i:02} {}", "é".repeat(400))).collect();
        let url = facts(log).url(None);
        let encoded = url.split("&context=").nth(1).unwrap();
        assert!(encoded.len() <= MAX_CONTEXT, "{}", encoded.len());
        let text = context_of(&url);
        assert!(text.ends_with('…') && text.contains("\n39 "), "the newest line is kept");
        assert!(!text.contains("\n00 "), "the oldest went first");
    }

    #[test]
    fn without_a_module_or_a_log_it_says_so() {
        let f = Facts { version: "5.32.0".into(), os: "windows x86_64".into(), ..Facts::default() };
        assert_eq!(
            context_of(&f.url(None)),
            "Moonglow: 5.32.0\nOS: windows x86_64\nModule: none open"
        );
    }
}
