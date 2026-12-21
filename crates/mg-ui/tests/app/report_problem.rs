//! Help › Report a Problem… (Layonara's build): the report form, opened
//! in the browser with Moonglow's version and its last log line.

use crate::common::*;

#[test]
fn report_a_problem_opens_the_form_with_the_facts() {
    let mut app = app_with(Vec::new());
    app.log.error("Could not compile nw_s0_fire: syntax error");
    let mut h = harness(app, 1280.0, 800.0);
    h.run();
    h.get_by_label("Top Bar").get_by_label("Help").click();
    h.run();
    h.get_by_label_contains("Report a Problem").click();
    // (Step by step: a frame's commands are that frame's.)
    let mut opened = Vec::new();
    for _ in 0..4 {
        h.step();
        for c in &h.output().platform_output.commands {
            if let egui::OutputCommand::OpenUrl(u) = c {
                opened.push(u.url.clone());
            }
        }
    }
    let [url] = opened.as_slice() else { panic!("one page opened: {opened:?}") };
    let start = "https://www.layonara.com/editor/report?area=moonglow&title=&context=";
    assert!(url.starts_with(start), "{url}");
    let context = &url[start.len()..];
    let version = mg_core::release::version();
    assert!(context.starts_with(&format!("Moonglow%3A%20{version}")), "{context}");
    assert!(context.contains("Module%3A%20none%20open"), "{context}");
    assert!(context.contains("error%3A%20Could%20not%20compile%20nw_s0_fire"), "{context}");
}
