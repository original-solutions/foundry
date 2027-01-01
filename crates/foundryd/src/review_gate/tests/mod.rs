use super::answer::New;
use super::finding::{Earlier, Finding, Severity, Site, State};

mod answers;
mod command;
mod comment;
mod marks;
mod material;
mod patch;
mod posted;
mod prompts;
mod report;
mod rules;
mod run;
mod scores;
mod state;

pub(super) fn is_closed(body: &str) -> bool {
    crate::factory::github::read::FindingThread::read(body)
        .expect("a finding's thread")
        .ended
}

pub(super) fn site(text: &str) -> Site {
    Site::parse(text).expect("a site")
}

pub(super) fn finding(title: &str, severity: Severity, sites: &[&str]) -> Finding {
    Finding {
        title: title.to_owned(),
        scenario: format!("how {title} happens"),
        severity,
        fix: format!("fix {title}"),
        sites: sites.iter().map(|at| site(at)).collect(),
        evidence: String::new(),
        ruled_out: String::new(),
        personas: vec![format!("who found {title}")],
        joined: Vec::new(),
    }
}

pub(super) fn new(id: &str, severity: Severity, sites: &[&str]) -> New {
    New {
        id: id.to_owned(),
        finding: finding(id, severity, sites),
    }
}

pub(super) fn earlier(id: &str, state: State, severity: Severity, sites: &[&str]) -> Earlier {
    Earlier {
        id: id.to_owned(),
        state,
        finding: finding(id, severity, sites),
        changed: Vec::new(),
    }
}
