use std::fmt::Write;

use super::rules::{Did, Held};
use super::run::Reviewed;

#[must_use]
pub fn text(reviewed: &Reviewed) -> String {
    let mut out = String::new();
    for persona in &reviewed.personas {
        heading(
            &mut out,
            &format!("{} ({})", persona.name, persona.id),
            &persona.findings,
        );
        for held in &persona.findings {
            finding(&mut out, held);
            did(&mut out, &reviewed.did, &held.id);
        }
    }
    let raised = |one: &Did| {
        reviewed
            .personas
            .iter()
            .flat_map(|persona| &persona.findings)
            .any(|held| held.id == one.id)
    };
    let earlier: Vec<&Did> = reviewed.did.iter().filter(|one| !raised(one)).collect();
    if !earlier.is_empty() {
        line(&mut out, 0, "Earlier findings:");
        for one in earlier {
            line(
                &mut out,
                1,
                &format!("{} {} - {}", one.id, one.finding.title, one.did),
            );
        }
        out.push('\n');
    }
    heading(&mut out, "Open findings", &reviewed.open);
    for held in &reviewed.open {
        finding(&mut out, held);
        line(
            &mut out,
            2,
            &format!("From: {}", held.finding.personas.join(", ")),
        );
        for told in &held.finding.joined {
            line(
                &mut out,
                2,
                &format!("Also told as: {} - {}", told.title, told.scenario),
            );
        }
    }
    if !reviewed.fixed.is_empty() {
        heading(&mut out, "Fixed", &reviewed.fixed);
        for held in &reviewed.fixed {
            line(&mut out, 1, &format!("{} {}", held.id, held.finding.title));
        }
    }
    out.push('\n');
    if !reviewed.checked {
        line(
            &mut out,
            0,
            "The checker did not run: there was nothing to check.",
        );
    }
    if !reviewed.binary.is_empty() {
        line(
            &mut out,
            0,
            &format!("Binary files, not reviewed: {}", reviewed.binary.join(", ")),
        );
    }
    if let Some(why) = &reviewed.whole {
        line(
            &mut out,
            0,
            &format!("The whole change was read as new: {why}"),
        );
    }
    line(&mut out, 0, &format!("Score: {}/5", reviewed.score));
    out
}

fn heading(out: &mut String, name: &str, findings: &[Held]) {
    let count = match findings.len() {
        0 => "none".to_owned(),
        count => count.to_string(),
    };
    line(out, 0, &format!("{name}: {count}"));
}

fn finding(out: &mut String, held: &Held) {
    let one = &held.finding;
    line(
        out,
        1,
        &format!("{} [{}] {}", held.id, one.severity.word(), one.title),
    );
    let sites: Vec<String> = one.sites.iter().map(ToString::to_string).collect();
    line(out, 2, &format!("At: {}", sites.join(", ")));
    line(out, 2, &one.scenario);
    if !one.fix.trim().is_empty() {
        line(out, 2, &format!("Fix: {}", one.fix));
    }
}

fn did(out: &mut String, all: &[Did], id: &str) {
    for one in all.iter().filter(|one| one.id == id) {
        line(out, 2, &format!("The checker: {}", one.did));
    }
}

fn line(out: &mut String, depth: usize, text: &str) {
    for part in text.trim().lines() {
        let shown = plain(part);
        let _ = writeln!(out, "{:width$}{shown}", "", width = depth * 2);
    }
}

pub(super) fn plain(text: &str) -> String {
    text.chars().filter(|one| !one.is_control()).collect()
}
