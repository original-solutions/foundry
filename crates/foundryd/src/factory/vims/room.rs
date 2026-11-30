//! What a Vims project's claim, gate, wake, resume and feedback round each need before they
//! start (P2c, "Claiming"): the lease holder's sign-in, its login, the templates, the profile's
//! skill, and room in the vCPU limit.
//!
//! [`ready`] checks the first four once a pass, in that order, each failing with a fixed phrase
//! that names the condition. What Vims said reaches a phrase only through P2's rule for comments.
//! A call that gets no answer is [`NotReady::Unasked`]: nothing is known, the step waits for the
//! next pass, and no condition is said to fail. Room is [`room_left`]: `vims quota show` does not
//! count running workspaces (check 12), so the worker counts the vCPU of the workspaces its
//! `host_run` records hold as running against `host:vims.vcpu_limit`, and this only compares.

use foundry_proto::factory::VimsOptions;

use super::{GithubLinks, Vims, VimsError};
use crate::factory::{github_repo, text};

/// The skill the Vims profile must hold.
pub const SKILL: &str = "factory-build";

/// The vCPU of the machine each template gives: the one a build, resume or feedback workspace
/// is made from, and the one a gate's is. A project that names no gate template gates on the
/// build template's machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizes {
    pub build: u32,
    pub gate: u32,
}

/// Why a project may not start anything this pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotReady {
    /// A condition fails: Vims answered, and the answer says so. The project is left idle with
    /// the reason.
    Refused(String),
    /// A call got no answer, so the conditions are not known this pass.
    Unasked(String),
}

impl NotReady {
    /// The reason, as the status shows it.
    pub fn reason(&self) -> &str {
        match self {
            NotReady::Refused(reason) | NotReady::Unasked(reason) => reason,
        }
    }
}

/// What a pass asks: the project's login and repo, and its templates.
#[derive(Clone, Copy, Debug)]
pub struct Ask<'a> {
    /// The login the project acts as, which Vims must name for the repo's owner.
    pub login: &'a str,
    /// The repo, `owner/name`.
    pub repo: &'a str,
    /// The project's templates.
    pub options: &'a VimsOptions,
}

/// The reason for a call that got no answer, from what it said, through P2's comment rule.
fn unasked(error: &VimsError) -> NotReady {
    NotReady::Unasked(text::for_comment(&format!(
        "Vims could not be asked: {error}"
    )))
}

/// Checks the conditions of "Claiming", in order: the sign-in (`github`, which the pass has
/// read once), the login, the template and the gate template, and the profile's skill. The
/// machines' sizes are those of the templates.
pub fn ready(
    vims: &dyn Vims,
    ask: &Ask<'_>,
    github: &Result<GithubLinks, VimsError>,
) -> Result<Sizes, NotReady> {
    let links = match github {
        Ok(links) => links,
        Err(VimsError::Refused { refusal, .. }) => {
            return Err(NotReady::Refused(text::for_comment(&format!(
                "this machine cannot sign in to Vims: {refusal}"
            ))));
        }
        Err(error) => return Err(unasked(error)),
    };
    let owner = ask
        .repo
        .split_once('/')
        .map_or(ask.repo, |(owner, _)| owner);
    if !links
        .login_for(owner)
        .is_some_and(|named| named.eq_ignore_ascii_case(ask.login))
    {
        return Err(NotReady::Refused(format!(
            "Vims does not name {} for {owner}",
            ask.login
        )));
    }
    let Some(name) = ask.options.template() else {
        return Err(NotReady::Refused(
            "the project names no Vims template".into(),
        ));
    };
    let build = vcpu_of(vims, name, ask.repo, "the build template")?;
    let gate = match ask.options.gate_template() {
        Some(gate) if gate != name => vcpu_of(vims, gate, ask.repo, "the gate template")?,
        _ => build,
    };
    match vims.profile_has_skill(SKILL) {
        Ok(true) => {}
        Ok(false) => {
            return Err(NotReady::Refused(format!(
                "the Vims profile does not hold the {SKILL} skill"
            )));
        }
        Err(VimsError::Refused { refusal, .. }) => {
            return Err(NotReady::Refused(text::for_comment(&format!(
                "Vims refused to show its profile: {refusal}"
            ))));
        }
        Err(error) => return Err(unasked(&error)),
    }
    Ok(Sizes { build, gate })
}

/// The vCPU of the machine of template `name`, which must exist, not be retired and have `repo`
/// as a source. `which` names it in a reason.
fn vcpu_of(vims: &dyn Vims, name: &str, repo: &str, which: &str) -> Result<u32, NotReady> {
    let template = match vims.template(name) {
        Ok(template) => template,
        Err(error)
            if error
                .refusal()
                .is_some_and(|refusal| refusal.code == "NOT_FOUND") =>
        {
            return Err(NotReady::Refused(format!("{which} does not exist on Vims")));
        }
        Err(VimsError::Refused { refusal, .. }) => {
            return Err(NotReady::Refused(text::for_comment(&format!(
                "Vims refused to show {which}: {refusal}"
            ))));
        }
        Err(error) => return Err(unasked(&error)),
    };
    if template.retired {
        return Err(NotReady::Refused(format!("{which} is retired")));
    }
    let sourced = template.sources.iter().any(|source| {
        source
            .repo
            .as_deref()
            .and_then(source_repo)
            .is_some_and(|source| source.eq_ignore_ascii_case(repo))
    });
    if !sourced {
        return Err(NotReady::Refused(format!(
            "{which} does not have the project's repo as its source"
        )));
    }
    template.vcpu.ok_or_else(|| {
        NotReady::Refused(format!(
            "{which} gives no vCPU, so its room cannot be counted"
        ))
    })
}

/// The `owner/name` a template source names: a GitHub URL, or `owner/name` with or without a
/// `.git` suffix.
fn source_repo(source: &str) -> Option<String> {
    if let Some(repo) = github_repo(source) {
        return Some(repo);
    }
    let plain = source.trim().strip_suffix(".git").unwrap_or(source.trim());
    let (owner, name) = plain.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/'))
        .then(|| format!("{owner}/{name}"))
}

/// Whether `used` vCPU in use leave room under `limit` for a machine of `vcpu`.
pub fn room_left(limit: u32, used: u32, vcpu: u32) -> Result<(), String> {
    if used.saturating_add(vcpu) <= limit {
        Ok(())
    } else {
        Err(format!(
            "Vims's quota: {used} of {limit} vCPU in use, and the template takes {vcpu}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use foundry_proto::factory::VimsOptions;

    use super::*;
    use crate::factory::vims::{FakeVims, GithubLink, GithubLinks, Reply, VimsError};

    fn options(template: &str, gate: &str) -> VimsOptions {
        VimsOptions {
            template: template.into(),
            gate_template: gate.into(),
        }
    }

    fn template(name: &str, vcpu: u32, repo: &str) -> String {
        format!(
            r#"{{"name":"{name}","sourceKey":"golden:abc","vcpu":{vcpu},"sources":[{{"repo":"{repo}","path":"/workspace/w"}}]}}"#
        )
    }

    const PROFILE: &str = r#"{"skills":["factory-build"]}"#;

    fn links(login: &str) -> Result<GithubLinks, VimsError> {
        Ok(GithubLinks {
            links: vec![GithubLink {
                owner: Some("Acme".into()),
                login: login.into(),
            }],
        })
    }

    fn ask<'a>(options: &'a VimsOptions) -> Ask<'a> {
        Ask {
            login: "tomkaczocha",
            repo: "acme/widgets",
            options,
        }
    }

    fn good(fake: &FakeVims) {
        fake.on(
            "templates show",
            Reply::ok(template("w", 4, "acme/widgets")),
        );
        fake.on("profile show", Reply::ok(PROFILE));
    }

    fn calls(fake: &FakeVims) -> Vec<String> {
        fake.calls()
            .iter()
            .map(|c| c.command().to_owned())
            .collect()
    }

    fn not_ready(answer: Result<Sizes, NotReady>) -> NotReady {
        answer.expect_err("not ready")
    }

    #[test]
    fn a_project_that_meets_every_condition_is_ready_with_the_size_of_each_machine() {
        let fake = FakeVims::new();
        fake.on(
            "templates show",
            Reply::ok(template("w", 4, "acme/widgets")),
        );
        fake.on(
            "templates show",
            Reply::ok(template("g", 2, "acme/widgets")),
        );
        fake.on("profile show", Reply::ok(PROFILE));
        let options = options("w", "g");
        let sizes = ready(&fake, &ask(&options), &links("TomKaczocha")).unwrap();
        assert_eq!(sizes, Sizes { build: 4, gate: 2 });
    }

    #[test]
    fn with_no_gate_template_the_gate_takes_the_build_template_s_machine_and_it_is_read_once() {
        let fake = FakeVims::new();
        good(&fake);
        let options = options("w", "");
        let sizes = ready(&fake, &ask(&options), &links("tomkaczocha")).unwrap();
        assert_eq!(sizes, Sizes { build: 4, gate: 4 });
        assert_eq!(calls(&fake), ["templates show", "profile show"]);
    }

    #[test]
    fn a_sign_in_vims_refuses_is_not_ready_and_says_so_with_no_further_call() {
        let fake = FakeVims::new();
        let refused = Err(VimsError::Refused {
            command: "vims github".into(),
            refusal: crate::factory::vims::Refusal::new("UNAUTHORIZED", "the token is bad"),
        });
        let options = options("w", "");
        let why = not_ready(ready(&fake, &ask(&options), &refused));
        assert!(
            matches!(&why, NotReady::Refused(text) if text.starts_with("this machine cannot sign in to Vims")),
            "{why:?}"
        );
        assert!(calls(&fake).is_empty());
    }

    #[test]
    fn a_sign_in_that_gets_no_answer_is_not_ready_for_this_pass_only() {
        let fake = FakeVims::new();
        let none = Err(VimsError::Timeout {
            command: "vims github".into(),
            seconds: 30,
        });
        let options = options("w", "");
        let why = not_ready(ready(&fake, &ask(&options), &none));
        assert!(matches!(why, NotReady::Unasked(_)), "{why:?}");
        assert!(why.reason().contains("could not be asked"), "{why:?}");
    }

    #[test]
    fn a_login_that_is_not_the_projects_is_not_ready_and_the_templates_are_not_read() {
        let fake = FakeVims::new();
        let options = options("w", "");
        let why = not_ready(ready(&fake, &ask(&options), &links("someone-else")));
        assert_eq!(
            why,
            NotReady::Refused("Vims does not name tomkaczocha for acme".into())
        );
        assert!(calls(&fake).is_empty());
    }

    #[test]
    fn a_template_that_is_missing_retired_blank_or_not_sourcing_the_repo_is_not_ready() {
        let options = options("w", "");
        let missing = FakeVims::new();
        missing.on(
            "templates show",
            Reply::refused("NOT_FOUND", "no such template"),
        );
        let why = not_ready(ready(&missing, &ask(&options), &links("tomkaczocha")));
        assert!(
            matches!(&why, NotReady::Refused(t) if t.contains("does not exist")),
            "{why:?}"
        );

        let retired = FakeVims::new();
        retired.on(
            "templates show",
            Reply::ok(r#"{"name":"w","sourceKey":"golden:a","vcpu":4,"retired":true,"sources":[{"repo":"acme/widgets","path":"/w"}]}"#),
        );
        let why = not_ready(ready(&retired, &ask(&options), &links("tomkaczocha")));
        assert!(
            matches!(&why, NotReady::Refused(t) if t.contains("is retired")),
            "{why:?}"
        );

        let other = FakeVims::new();
        other.on("templates show", Reply::ok(template("w", 4, "acme/other")));
        let why = not_ready(ready(&other, &ask(&options), &links("tomkaczocha")));
        assert!(
            matches!(&why, NotReady::Refused(t) if t.contains("repo as its source")),
            "{why:?}"
        );

        let blank = VimsOptions::default();
        let why = not_ready(ready(&FakeVims::new(), &ask(&blank), &links("tomkaczocha")));
        assert!(
            matches!(&why, NotReady::Refused(t) if t.contains("names no Vims template")),
            "{why:?}"
        );
    }

    #[test]
    fn a_template_that_gives_no_vcpu_is_not_ready_since_its_room_cannot_be_counted() {
        let fake = FakeVims::new();
        fake.on(
            "templates show",
            Reply::ok(r#"{"name":"w","sourceKey":"golden:a","sources":[{"repo":"acme/widgets","path":"/w"}]}"#),
        );
        let options = options("w", "");
        let why = not_ready(ready(&fake, &ask(&options), &links("tomkaczocha")));
        assert!(
            matches!(&why, NotReady::Refused(t) if t.contains("gives no vCPU, so its room cannot be counted")),
            "{why:?}"
        );
    }

    #[test]
    fn a_template_read_that_gets_no_answer_is_unasked_not_refused() {
        let fake = FakeVims::new();
        fake.on("templates show", Reply::timeout());
        let options = options("w", "");
        let why = not_ready(ready(&fake, &ask(&options), &links("tomkaczocha")));
        assert!(matches!(why, NotReady::Unasked(_)), "{why:?}");
    }

    #[test]
    fn the_gate_template_is_checked_as_the_build_template_is() {
        let options = options("w", "g");
        let retired = FakeVims::new();
        retired.on(
            "templates show",
            Reply::ok(template("w", 4, "acme/widgets")),
        );
        retired.on(
            "templates show",
            Reply::ok(r#"{"name":"g","sourceKey":"golden:a","vcpu":2,"retired":true,"sources":[{"repo":"acme/widgets","path":"/w"}]}"#),
        );
        let why = not_ready(ready(&retired, &ask(&options), &links("tomkaczocha")));
        assert!(
            matches!(&why, NotReady::Refused(t) if t.contains("gate template") && t.contains("is retired")),
            "{why:?}"
        );
        let other = FakeVims::new();
        other.on(
            "templates show",
            Reply::ok(template("w", 4, "acme/widgets")),
        );
        other.on("templates show", Reply::ok(template("g", 2, "acme/other")));
        let why = not_ready(ready(&other, &ask(&options), &links("tomkaczocha")));
        assert!(
            matches!(&why, NotReady::Refused(t) if t.contains("gate template") && t.contains("repo as its source")),
            "{why:?}"
        );
    }

    #[test]
    fn a_profile_without_the_factory_build_skill_is_not_ready() {
        let fake = FakeVims::new();
        fake.on(
            "templates show",
            Reply::ok(template("w", 4, "acme/widgets")),
        );
        fake.on("profile show", Reply::ok(r#"{"skills":["other"]}"#));
        let options = options("w", "");
        let why = not_ready(ready(&fake, &ask(&options), &links("tomkaczocha")));
        assert_eq!(
            why,
            NotReady::Refused("the Vims profile does not hold the factory-build skill".into())
        );
        let silent = FakeVims::new();
        silent.on(
            "templates show",
            Reply::ok(template("w", 4, "acme/widgets")),
        );
        silent.on("profile show", Reply::timeout());
        let why = not_ready(ready(&silent, &ask(&options), &links("tomkaczocha")));
        assert!(matches!(why, NotReady::Unasked(_)), "{why:?}");
    }

    #[test]
    fn what_vims_said_reaches_a_reason_only_through_the_comment_rule() {
        let fake = FakeVims::new();
        fake.on(
            "templates show",
            Reply::refused(
                "PRECONDITION_FAILED",
                "token abcdefghij1234567890KLMNOPQRST was bad",
            ),
        );
        let options = options("w", "");
        let why = not_ready(ready(&fake, &ask(&options), &links("tomkaczocha")));
        assert!(
            !why.reason().contains("abcdefghij1234567890KLMNOPQRST"),
            "{why:?}"
        );
    }

    #[test]
    fn room_is_what_the_limit_leaves_after_the_vcpu_in_use() {
        assert_eq!(room_left(8, 4, 4), Ok(()));
        assert_eq!(room_left(8, 0, 8), Ok(()));
        assert_eq!(
            room_left(8, 5, 4),
            Err("Vims's quota: 5 of 8 vCPU in use, and the template takes 4".to_owned())
        );
    }
}
