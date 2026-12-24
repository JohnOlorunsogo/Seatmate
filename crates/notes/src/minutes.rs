use std::fmt::Write;

use seatmate_store::clock;

use crate::{Item, Notes};

/// What Seatmate knows about a meeting without a language model.
pub struct About<'a> {
    pub title: &'a str,
    /// Date and time, as the user writes them.
    pub when: &'a str,
    pub duration: &'a str,
    pub attendees: Option<&'a str>,
}

/// The minutes as Markdown.
pub fn minutes(about: &About<'_>, notes: &Notes) -> String {
    let mut text = format!("# Minutes: {}\n\n", about.title);
    let _ = writeln!(text, "- **Date:** {}", about.when);
    let _ = writeln!(text, "- **Duration:** {}", about.duration);
    if let Some(names) = about.attendees {
        let _ = writeln!(text, "- **Attendees:** {names}");
    }
    let mut section = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            let _ = write!(text, "\n## {title}\n\n{}\n", lines.join("\n"));
        }
    };
    let bullet = |item: &Item| format!("- {}{}", item.text, at(item.start_ms));
    if !notes.overview.is_empty() {
        section("Summary", vec![notes.overview.clone()]);
    }
    let topics = notes.topics.iter().enumerate().map(|(i, topic)| {
        let points: Vec<_> = topic.points.iter().map(bullet).collect();
        format!("{}### {}\n\n{}", if i > 0 { "\n" } else { "" }, topic.title, points.join("\n"))
    });
    section("Discussion", topics.collect());
    section("Decisions", notes.decisions.iter().map(bullet).collect());
    let actions = notes.actions.iter().map(|action| {
        let owner = action.owner.as_ref().map(|who| format!("**{who}:** ")).unwrap_or_default();
        let due = action.due.as_ref().map(|due| format!(" (due: {due})")).unwrap_or_default();
        format!("- [ ] {owner}{}{due}{}", action.text, at(action.start_ms))
    });
    section("Action items", actions.collect());
    section("Open questions", notes.questions.iter().map(bullet).collect());
    text
}

fn at(start_ms: Option<i64>) -> String {
    start_ms.map(|ms| format!(" ({})", clock(ms))).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Topic};

    #[test]
    fn minutes_leave_out_what_there_is_not() {
        let item = |text: &str| Item { text: text.into(), start_ms: Some(65_000) };
        let notes = Notes {
            overview: "The launch moves to May.".into(),
            topics: vec![Topic {
                title: "Launch".into(),
                points: vec![item("April is too early")],
            }],
            decisions: vec![item("Launch on 4 May")],
            actions: vec![Action {
                text: "Tell the client".into(),
                owner: Some("Kwame".into()),
                due: Some("Friday".into()),
                start_ms: None,
            }],
            ..Notes::default()
        };
        let about = About { title: "Launch", when: "4 April", duration: "20 min", attendees: None };
        assert_eq!(
            minutes(&about, &notes),
            "# Minutes: Launch\n\n- **Date:** 4 April\n- **Duration:** 20 min\n\n\
             ## Summary\n\nThe launch moves to May.\n\n\
             ## Discussion\n\n### Launch\n\n- April is too early (0:01:05)\n\n\
             ## Decisions\n\n- Launch on 4 May (0:01:05)\n\n\
             ## Action items\n\n- [ ] **Kwame:** Tell the client (due: Friday)\n"
        );
    }
}
