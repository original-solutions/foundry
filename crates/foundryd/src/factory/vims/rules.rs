//! What only Vims decides when a project is turned onto it: whose repos may be built there, the
//! login its runs act as, whether the templates exist, check out the project's repo and give a
//! vCPU, and whether the profile holds the factory-build skill.
//!
//! The acting coordinator checks the cheap rules from the settings it holds, then asks Vims once
//! ([`ask_vims`]) when all of them pass, for a turn-on and for a change of the templates of a
//! project Vims stays on for. A turn-on asks about the login and the profile too; a change asks
//! about the templates only. Every reason here is a fixed phrase that reads
//! after a machine's id and names the rule and the edit that was made; none carries a setting value, and none carries what
//! Vims said, which can quote output.

use std::sync::Arc;

use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
use foundry_proto::settings::SharedSettings;

use super::{Template, TemplateSource, Vims, VimsError};
use crate::factory::github_repo;

/// The keys of the fields a refusal names, as the settings' JSON names them: the web places a
/// refusal beside the field by its key, never by its sentence.
pub mod field {
    /// `host:vims.owners`.
    pub const OWNERS: &str = "owners";
    /// `host:vims.login`, or a project's `login`, which the coordinator writes from it.
    pub const LOGIN: &str = "login";
    /// `host:vims.vcpu_limit`.
    pub const VCPU_LIMIT: &str = "vcpu_limit";
    /// A project's host switch, or the fleet switch of a project's factory setting, which a
    /// factory edit's refusal names.
    pub const ON: &str = "on";
    /// The logins of a project's factory setting, which a factory edit's refusal names.
    pub const LOGINS: &str = "logins";
    /// A project's host pause switch.
    pub const PAUSED: &str = "paused";
    /// A project's build template.
    pub const TEMPLATE: &str = "template";
    /// A project's gate template.
    pub const GATE_TEMPLATE: &str = "gate_template";
    /// The project's fleet switch, `factory:<project>`, which a host refusal can name.
    pub const FACTORY: &str = "factory";
    /// The kind of a project's host.
    pub const KIND: &str = "kind";
    pub const RELAY: &str = "relay";
}

/// Why an edit is refused: a fixed sentence, and the key of the field it names ([`field`]) when
/// it names one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub why: String,
    pub field: Option<&'static str>,
    pub runs: Vec<foundry_proto::factory::UnendedRun>,
}

impl Refusal {
    /// A refusal for `why` that names `field`.
    pub fn of(why: impl Into<String>, field: Option<&'static str>) -> Self {
        Self {
            why: why.into(),
            field,
            runs: Vec::new(),
        }
    }
}

/// The reason for a host setting of a repo whose owner is not among `host:vims.owners`.
pub const OWNER_NOT_LISTED: &str =
    "cannot set a host setting for a repo whose owner is not in host:vims.owners";

/// The reason for an edit of a Vims project's login that is not the stored one.
pub const LOGIN_EDITED: &str = "cannot edit a Vims project's login directly: turning Vims on \
                                writes it from host:vims.login";

/// The reason for a turn-on while `host:vims.login` is blank.
pub const NO_FLEET_LOGIN: &str = "cannot turn vims on while host:vims.login is blank";

/// The reason for a turn-on on a machine that holds no token for `host:vims.login`.
pub const NO_TOKEN: &str =
    "cannot turn vims on: this machine holds no github:<login> token for host:vims.login";

/// The reason for a change to `host:vims.owners` that takes out an owner a project with Vims on
/// still has.
pub const OWNER_IN_USE: &str =
    "cannot take an owner out of host:vims.owners while a project of that owner has vims on";

/// The reason for an ask on a coordinator that has no Vims client, for `ask`.
pub fn no_client(ask: &VimsAsk) -> Refusal {
    Refusal::of(
        format!("has no Vims client to ask, so it {}", ask.lead()),
        Some(ask.edited()),
    )
}

/// The reason for an ask whose project changed while Vims was asked too many times, for `ask`.
pub fn changed_while_asked(ask: &VimsAsk) -> Refusal {
    Refusal::of(
        format!(
            "{}: the project changed while Vims was asked; try again",
            ask.lead()
        ),
        Some(ask.edited()),
    )
}

/// What the coordinator asks of Vims before it numbers an edit that turns Vims on, or that
/// changes the templates of a project Vims stays on for: the repo, the login when a turn-on asks
/// for it, and the templates named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VimsAsk {
    /// The repo as `owner/name`.
    pub repo: String,
    /// `host:vims.login`, the login the project would act as, which Vims must name for the
    /// repo. `Some` only at turn-on, which also asks whether the profile holds the factory-build
    /// skill: a change of templates asks nothing of the login or the profile.
    pub login: Option<String>,
    /// The build template.
    pub template: String,
    /// The gate template, when one is named.
    pub gate_template: Option<String>,
}

impl VimsAsk {
    /// How a reason for this ask begins: it names the edit that was made.
    pub fn lead(&self) -> &'static str {
        lead(self.login.is_some())
    }

    /// The field a refusal that is not about one template or the login names: the host switch
    /// for a turn-on, the template for a change of templates.
    fn edited(&self) -> &'static str {
        if self.login.is_some() {
            field::ON
        } else {
            field::TEMPLATE
        }
    }
}

/// How a reason for an edit begins: a turn-on, or a change of the templates of a project Vims
/// stays on for.
pub fn lead(turning_on: bool) -> &'static str {
    if turning_on {
        "cannot turn vims on"
    } else {
        "cannot change the vims templates"
    }
}

/// Vims's fleet settings as `held` has them, or the defaults when it has none.
fn settings(held: &SharedSettings) -> VimsSettings {
    match held.host.get(&HostKind::Vims) {
        Some(HostSettings::Vims(settings)) => settings.clone(),
        None => VimsSettings::default(),
    }
}

/// The vCPU every Vims project's running workspaces are counted against: `host:vims.vcpu_limit`.
pub fn vcpu_limit(held: &SharedSettings) -> u32 {
    settings(held).vcpu_limit
}

/// The repo owners whose projects may be built on Vims: `host:vims.owners`.
pub fn owners(held: &SharedSettings) -> Vec<String> {
    settings(held).owners
}

/// The login Vims runs act as: `host:vims.login`.
pub fn fleet_login(held: &SharedSettings) -> String {
    settings(held).login
}

pub fn relay(held: &SharedSettings) -> bool {
    settings(held).relay
}

/// The owner of the GitHub repo that `url` clones, or `None` for any other repo.
pub fn owner_of(url: &str) -> Option<String> {
    let repo = github_repo(url)?;
    repo.split_once('/').map(|(owner, _)| owner.to_owned())
}

/// Whether `owner` is among `owners`, compared trimmed and without case: the one match of an
/// owner against `host:vims.owners`.
pub fn owner_listed(owners: &[String], owner: &str) -> bool {
    owners
        .iter()
        .any(|listed| listed.trim().eq_ignore_ascii_case(owner))
}

/// Whether the owner of the repo at `url` is among `host:vims.owners`. A repo that is not on
/// GitHub has no owner, so is never allowed.
pub fn allowed(held: &SharedSettings, url: &str) -> bool {
    owner_of(url).is_some_and(|owner| owner_listed(&owners(held), &owner))
}

/// The reason for an ask whose Vims calls did not all end by the deadline, for `ask`.
fn not_in_time(ask: &VimsAsk) -> Refusal {
    Refusal::of(
        format!("{}: Vims did not answer in time; try again", ask.lead()),
        Some(ask.edited()),
    )
}

/// The reason for an ask whose Vims call gave no answer to decide on, for `ask`. It leaves
/// out the error's text: it can quote output.
fn could_not_ask(ask: &VimsAsk) -> Refusal {
    Refusal::of(
        format!(
            "{}: Vims could not be asked, so what it has is not known; try again",
            ask.lead()
        ),
        Some(ask.edited()),
    )
}

/// The reason for a template name that starts with `-`, which `vims` would read as a flag, led
/// by `lead`.
pub fn template_dash(lead: &str) -> String {
    format!("{lead}: a template name starts with `-`")
}

/// The field a template name that starts with `-` is in: the gate template when it is the one
/// that does, else the template.
pub fn dashed_field(gate_template: Option<&str>) -> &'static str {
    if gate_template.is_some_and(|name| name.starts_with('-')) {
        field::GATE_TEMPLATE
    } else {
        field::TEMPLATE
    }
}

/// Asks Vims whether `ask` may go ahead: when it has a login, `vims github` must name it for the
/// owner and the profile must hold the factory-build skill; and each template named must exist,
/// not be retired, have the project's repo as a source and give a vCPU, as a claim needs. Its
/// calls (the logins, the template, the gate template and the profile) run together, each on a
/// blocking thread, and all ended by `until`: past it the ask is refused as not answered in
/// time. A call still running then is left to end on its own, within the 30 seconds one call
/// has. Each reason begins with [`VimsAsk::lead`].
pub async fn ask_vims(
    vims: Arc<dyn Vims>,
    ask: VimsAsk,
    until: tokio::time::Instant,
) -> Result<(), Refusal> {
    let together = async {
        let login = ask.login.clone().map(|login| {
            let (vims, ask) = (vims.clone(), ask.clone());
            tokio::task::spawn_blocking(move || check_login(&*vims, &ask, &login))
        });
        let template = {
            let (vims, ask) = (vims.clone(), ask.clone());
            tokio::task::spawn_blocking(move || {
                check_template(&*vims, &ask, &ask.template, "the template", field::TEMPLATE)
            })
        };
        let gate = ask.gate_template.clone().map(|name| {
            let (vims, ask) = (vims.clone(), ask.clone());
            tokio::task::spawn_blocking(move || {
                check_template(
                    &*vims,
                    &ask,
                    &name,
                    "the gate template",
                    field::GATE_TEMPLATE,
                )
            })
        });
        let skill = ask.login.as_ref().map(|_| {
            let (vims, ask) = (vims.clone(), ask.clone());
            tokio::task::spawn_blocking(move || check_skill(&*vims, &ask))
        });
        let mut answers = Vec::new();
        if let Some(login) = login {
            answers.push(login.await);
        }
        answers.push(template.await);
        if let Some(gate) = gate {
            answers.push(gate.await);
        }
        if let Some(skill) = skill {
            answers.push(skill.await);
        }
        for answer in answers {
            answer.unwrap_or_else(|_| Err(could_not_ask(&ask)))?;
        }
        Ok(())
    };
    tokio::time::timeout_at(until, together)
        .await
        .unwrap_or_else(|_| Err(not_in_time(&ask)))
}

/// Checks that `vims github` names `login` for the repo of `ask`, without case.
fn check_login(vims: &dyn Vims, ask: &VimsAsk, login: &str) -> Result<(), Refusal> {
    let links = vims.github().map_err(|_| could_not_ask(ask))?;
    if links.names(&ask.repo, login) {
        Ok(())
    } else {
        Err(Refusal::of(
            format!(
                "{} until Vims names host:vims.login for the repo",
                lead(true)
            ),
            Some(field::LOGIN),
        ))
    }
}

/// Checks that the profile holds the factory-build skill.
fn check_skill(vims: &dyn Vims, ask: &VimsAsk) -> Result<(), Refusal> {
    match profile_skill(vims) {
        Ok(()) => Ok(()),
        Err(SkillProblem::Unread(_)) => Err(could_not_ask(ask)),
        Err(problem) => Err(Refusal::of(
            format!("{}: {}", ask.lead(), problem.says()),
            Some(field::ON),
        )),
    }
}

/// Checks that Vims has the template `name`, that it is not retired, that the repo of `ask`
/// is one of its sources and that it gives a vCPU; `which` says in a reason whether it is the
/// build or the gate template, and `named` is the field it is.
fn check_template(
    vims: &dyn Vims,
    ask: &VimsAsk,
    name: &str,
    which: &str,
    named: &'static str,
) -> Result<(), Refusal> {
    let lead = ask.lead();
    match usable_template(vims, name, &ask.repo) {
        Ok(_) => Ok(()),
        Err(TemplateProblem::Unread(_)) => Err(could_not_ask(ask)),
        Err(problem) => Err(Refusal::of(
            format!("{lead}: {which} {}", problem.says()),
            Some(named),
        )),
    }
}

/// Why a template does not serve a repo: what a turn-on and every claim check alike.
#[derive(Debug)]
pub(super) enum TemplateProblem {
    /// Vims has no template of that name.
    Missing,
    /// The template is retired.
    Retired,
    /// None of the template's sources is the repo.
    NotSourced,
    /// The template gives no vCPU, so the room it takes cannot be counted.
    NoVcpu,
    /// Vims refused to show it, or did not answer.
    Unread(VimsError),
}

impl TemplateProblem {
    /// What is wrong with the template, after its name in a reason.
    pub(super) fn says(&self) -> &'static str {
        match self {
            Self::Missing => "does not exist on Vims",
            Self::Retired => "is retired",
            Self::NotSourced => "does not have the project's repo as its source",
            Self::NoVcpu => "gives no vCPU, so its room cannot be counted",
            Self::Unread(_) => "could not be read from Vims",
        }
    }
}

/// The vCPU of the template `name`, when Vims has it, it is not retired, `repo` is one of its
/// sources and it gives a vCPU.
pub(super) fn usable_template(
    vims: &dyn Vims,
    name: &str,
    repo: &str,
) -> Result<u32, TemplateProblem> {
    let template = match vims.template(name) {
        Ok(template) => template,
        Err(error)
            if error
                .refusal()
                .is_some_and(|refusal| refusal.code == "NOT_FOUND") =>
        {
            return Err(TemplateProblem::Missing);
        }
        Err(error) => return Err(TemplateProblem::Unread(error)),
    };
    if template.retired {
        return Err(TemplateProblem::Retired);
    }
    if repo_source(&template, repo).is_none() {
        return Err(TemplateProblem::NotSourced);
    }
    template.vcpu.ok_or(TemplateProblem::NoVcpu)
}

/// The skill the Vims profile must hold.
pub const SKILL: &str = "factory-build";

/// Why the profile does not serve a build: what a turn-on and every claim check alike.
#[derive(Debug)]
pub(super) enum SkillProblem {
    /// The profile does not hold the skill.
    Missing,
    /// Vims refused to show the profile, or did not answer.
    Unread(VimsError),
}

impl SkillProblem {
    /// What is wrong with the profile, as a sentence of its own.
    pub(super) fn says(&self) -> String {
        match self {
            Self::Missing => format!("the Vims profile does not hold the {SKILL} skill"),
            Self::Unread(_) => "the Vims profile could not be read from Vims".to_owned(),
        }
    }
}

/// Whether the profile holds [`SKILL`].
pub(super) fn profile_skill(vims: &dyn Vims) -> Result<(), SkillProblem> {
    match vims.profile_has_skill(SKILL) {
        Ok(true) => Ok(()),
        Ok(false) => Err(SkillProblem::Missing),
        Err(error) => Err(SkillProblem::Unread(error)),
    }
}

/// The template's source for `repo`: the first whose repo, read by [`source_repo`], is `repo`
/// without case. A source that names no repo is never it. The one rule that a workspace's
/// create, a turn-on and each pass's readiness check all read a template's sources by.
pub(super) fn repo_source<'a>(template: &'a Template, repo: &str) -> Option<&'a TemplateSource> {
    template.sources.iter().find(|source| {
        source
            .repo
            .as_deref()
            .and_then(source_repo)
            .is_some_and(|named| named.eq_ignore_ascii_case(repo))
    })
}

/// The `owner/name` a template source names: a GitHub URL, or `owner/name` with or without a
/// `.git` suffix.
pub(super) fn source_repo(source: &str) -> Option<String> {
    if let Some(repo) = github_repo(source) {
        return Some(repo);
    }
    let plain = source.trim().strip_suffix(".git").unwrap_or(source.trim());
    let (owner, name) = plain.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/'))
        .then(|| format!("{owner}/{name}"))
}

/// Doubles of Vims for the tests of the turn-on check, here and in the coordinator.
#[cfg(test)]
pub(crate) mod testing {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use std::sync::Arc;

    use super::super::{Call, FakeVims, Vims, VimsError};

    /// Vims whose `github` and `profile show` answer from one fake and whose `templates show` of
    /// each name from the fake for that name, so the answers do not depend on the order calls arrive in.
    pub struct ByTemplate {
        pub github: FakeVims,
        pub templates: BTreeMap<String, FakeVims>,
    }

    impl Vims for ByTemplate {
        fn call(&self, call: &Call) -> Result<String, VimsError> {
            let argv = call.argv();
            let fake = match call.command() {
                "github" | "profile show" => Some(&self.github),
                "templates show" => self.templates.get(&argv[2]),
                _ => None,
            };
            match fake {
                Some(fake) => fake.call(call),
                None => Err(VimsError::NotRun {
                    command: call.text(),
                    reason: "nothing is scripted".into(),
                }),
            }
        }
    }

    /// Vims that takes `delay` before it answers each call, as `inner` does.
    pub struct Slow {
        pub inner: Arc<dyn Vims>,
        pub delay: Duration,
    }

    impl Vims for Slow {
        fn call(&self, call: &Call) -> Result<String, VimsError> {
            std::thread::sleep(self.delay);
            self.inner.call(call)
        }
    }

    /// Vims that runs `hook` before it answers each call, as `inner` does.
    pub struct Hooked {
        pub inner: Arc<dyn Vims>,
        pub hook: Box<dyn Fn() + Send + Sync>,
    }

    impl Vims for Hooked {
        fn call(&self, call: &Call) -> Result<String, VimsError> {
            (self.hook)();
            self.inner.call(call)
        }
    }
}

#[cfg(test)]
mod tests {
    use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
    use foundry_proto::settings::SharedSettings;

    use super::*;
    use crate::factory::vims::fake::real;
    use crate::factory::vims::{FakeVims, Reply};

    fn ask() -> VimsAsk {
        VimsAsk {
            repo: "Trilogy-Care/portal".into(),
            login: Some("tomkaczocha".into()),
            template: "portal".into(),
            gate_template: None,
        }
    }

    fn linked() -> String {
        real::github(&[("Trilogy-Care", "tomkaczocha")])
    }

    fn profile() -> String {
        real::profile(&["factory-build"])
    }

    fn template(repo: &str) -> Reply {
        Reply::ok(real::template("t", None, &[(repo, "/w/portal")], Some(4)))
    }

    fn retired_template(repo: &str) -> Reply {
        Reply::ok(real::retired(&real::template(
            "t",
            None,
            &[(repo, "/w/portal")],
            Some(4),
        )))
    }

    fn no_vcpu(repo: &str) -> Reply {
        Reply::ok(real::template("t", None, &[(repo, "/w/portal")], None))
    }

    fn fake(templates: &[Reply]) -> FakeVims {
        let fake = FakeVims::new();
        fake.on("github", Reply::ok(linked()));
        fake.on("profile show", Reply::ok(profile()));
        for reply in templates {
            fake.on("templates show", reply.clone());
        }
        fake
    }

    /// Asks `vims` about `ask`, far from any deadline.
    async fn check(vims: impl Vims + 'static, ask: &VimsAsk) -> Result<(), Refusal> {
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        ask_vims(Arc::new(vims), ask.clone(), until).await
    }

    /// What `vims` refuses `ask` for, and the field it names.
    async fn refusal(vims: impl Vims + 'static, ask: &VimsAsk) -> (String, Option<&'static str>) {
        let Refusal { why, field, .. } = check(vims, ask).await.expect_err("refused");
        (why, field)
    }

    #[tokio::test]
    async fn a_login_vims_names_for_the_owner_and_a_template_with_the_repo_pass() {
        let fake = fake(&[template("trilogy-care/portal")]);
        assert_eq!(check(fake, &ask()).await, Ok(()));
    }

    #[tokio::test]
    async fn a_source_given_as_a_url_matches_without_case_and_without_a_git_suffix() {
        for repo in [
            "https://github.com/trilogy-care/PORTAL.git",
            "git@github.com:Trilogy-Care/portal.git",
            "Trilogy-Care/portal.git",
        ] {
            let fake = fake(&[template(repo)]);
            assert_eq!(check(fake, &ask()).await, Ok(()), "{repo}");
        }
    }

    #[tokio::test]
    async fn a_login_vims_does_not_name_for_the_owner_is_refused_naming_the_setting() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(real::github(&[("Trilogy-Care", "someone")])),
        );
        let (why, field) = refusal(fake, &ask()).await;
        assert_eq!(field, Some("login"));
        assert!(why.contains("host:vims.login"), "{why}");
        assert!(!why.contains("someone"), "{why}");
    }

    #[tokio::test]
    async fn an_owner_vims_names_no_login_for_is_refused() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(real::github(&[("Other-Org", "tomkaczocha")])),
        );
        let (why, field) = refusal(fake, &ask()).await;
        assert_eq!(field, Some("login"));
        assert!(why.contains("host:vims.login"), "{why}");
    }

    #[tokio::test]
    async fn turn_on_passes_on_the_real_github_template_and_profile_answers() {
        let fake = FakeVims::new();
        fake.on("github", Reply::ok(real::GITHUB));
        fake.on("templates show", Reply::ok(real::TEMPLATE));
        fake.on("profile show", Reply::ok(real::PROFILE));
        let ask = VimsAsk {
            repo: "Trilogy-Care/tc-supplier-portal-v2".into(),
            template: "tc-supplier-portal-v2".into(),
            ..ask()
        };
        assert_eq!(check(fake, &ask).await, Ok(()));
    }

    #[tokio::test]
    async fn a_repo_the_owner_s_connection_does_not_list_is_refused() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(real::github_repos(
                "Trilogy-Care",
                "tomkaczocha",
                &["ledger"],
            )),
        );
        let (why, field) = refusal(fake, &ask()).await;
        assert_eq!(field, Some("login"));
        assert!(why.contains("host:vims.login for the repo"), "{why}");
    }

    #[tokio::test]
    async fn a_missing_template_is_refused_as_not_on_vims() {
        let fake = fake(&[Reply::refused("NOT_FOUND", "no template portal-secret")]);
        let (why, field) = refusal(fake, &ask()).await;
        assert_eq!(field, Some("template"));
        assert!(why.contains("the template does not exist on Vims"), "{why}");
        assert!(!why.contains("portal-secret"), "{why}");
    }

    #[tokio::test]
    async fn a_retired_template_is_refused() {
        let fake = fake(&[retired_template("Trilogy-Care/portal")]);
        let (why, field) = refusal(fake, &ask()).await;
        assert_eq!(field, Some("template"));
        assert!(why.contains("the template is retired"), "{why}");
    }

    #[tokio::test]
    async fn a_template_without_the_repo_as_a_source_is_refused() {
        let fake = fake(&[template("Trilogy-Care/other")]);
        let (why, field) = refusal(fake, &ask()).await;
        assert_eq!(field, Some("template"));
        assert!(
            why.contains("the template does not have the project's repo as its source"),
            "{why}"
        );
        assert!(!why.contains("other"), "{why}");
    }

    /// Vims whose logins and template are good and whose profile answers `profile`.
    fn with_profile(profile: Reply) -> FakeVims {
        let fake = FakeVims::new();
        fake.on("github", Reply::ok(linked()));
        fake.on("templates show", template("Trilogy-Care/portal"));
        fake.on("profile show", profile);
        fake
    }

    #[tokio::test]
    async fn a_template_that_gives_no_vcpu_is_refused_as_a_pass_would() {
        let (why, field) = refusal(fake(&[no_vcpu("Trilogy-Care/portal")]), &ask()).await;
        assert_eq!(
            why,
            "cannot turn vims on: the template gives no vCPU, so its room cannot be counted"
        );
        assert_eq!(field, Some("template"));
        let mut gated = ask();
        gated.gate_template = Some("gate".into());
        let (why, field) = refusal(by_template(no_vcpu("Trilogy-Care/portal")), &gated).await;
        assert_eq!(
            why,
            "cannot turn vims on: the gate template gives no vCPU, so its room cannot be counted"
        );
        assert_eq!(field, Some("gate_template"));
        assert_eq!(
            TemplateProblem::NoVcpu.says(),
            "gives no vCPU, so its room cannot be counted"
        );
    }

    #[tokio::test]
    async fn a_profile_without_the_factory_build_skill_is_refused_as_a_pass_would() {
        let fake = with_profile(Reply::ok(real::profile(&["other"])));
        let (why, field) = refusal(fake, &ask()).await;
        assert_eq!(
            why,
            "cannot turn vims on: the Vims profile does not hold the factory-build skill"
        );
        assert_eq!(field, Some("on"));
        assert_eq!(
            SkillProblem::Missing.says(),
            "the Vims profile does not hold the factory-build skill"
        );
    }

    #[tokio::test]
    async fn a_profile_that_cannot_be_asked_is_refused_as_vims_not_asked() {
        let silent = with_profile(Reply::timeout());
        let (why, field) = refusal(silent, &ask()).await;
        assert!(why.contains("Vims could not be asked"), "{why}");
        assert_eq!(field, Some("on"));
        let none = FakeVims::new();
        none.on("github", Reply::ok(linked()));
        none.on("templates show", template("Trilogy-Care/portal"));
        let (why, field) = refusal(none, &ask()).await;
        assert!(why.contains("Vims could not be asked"), "{why}");
        assert_eq!(field, Some("on"));
    }

    fn by_template(gate: Reply) -> testing::ByTemplate {
        let github = FakeVims::new();
        github.on("github", Reply::ok(linked()));
        github.on("profile show", Reply::ok(profile()));
        let build = FakeVims::new();
        build.on("templates show", template("Trilogy-Care/portal"));
        let gated = FakeVims::new();
        gated.on("templates show", gate);
        testing::ByTemplate {
            github,
            templates: [("portal".to_owned(), build), ("gate".to_owned(), gated)].into(),
        }
    }

    #[tokio::test]
    async fn a_gate_template_is_checked_and_named_as_the_gate_template() {
        let mut gated = ask();
        gated.gate_template = Some("gate".into());
        for (second, words) in [
            (
                Reply::refused("NOT_FOUND", ""),
                "the gate template does not exist on Vims",
            ),
            (
                retired_template("Trilogy-Care/portal"),
                "the gate template is retired",
            ),
            (
                template("Trilogy-Care/other"),
                "the gate template does not have the project's repo as its source",
            ),
        ] {
            let (why, field) = refusal(by_template(second), &gated).await;
            assert!(why.contains(words), "{why}");
            assert_eq!(field, Some("gate_template"));
        }
        let good = by_template(template("Trilogy-Care/portal"));
        assert_eq!(check(good, &gated).await, Ok(()));
    }

    #[tokio::test]
    async fn the_asks_run_together_and_answer_for_the_gate_template_too() {
        let mut gated = ask();
        gated.gate_template = Some("gate".into());
        let until = || tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let good = Arc::new(by_template(template("Trilogy-Care/portal")));
        assert_eq!(ask_vims(good, gated.clone(), until()).await, Ok(()));
        let retired = Arc::new(by_template(retired_template("Trilogy-Care/portal")));
        let refused = ask_vims(retired, gated, until())
            .await
            .expect_err("refused");
        assert!(
            refused.why.contains("the gate template is retired"),
            "{refused:?}"
        );
        assert_eq!(refused.field, Some("gate_template"));
        let none = ask_vims(Arc::new(FakeVims::new()), ask(), until())
            .await
            .expect_err("refused");
        assert!(none.why.contains("Vims could not be asked"), "{none:?}");
        assert_eq!(none.field, Some("on"));
    }

    #[tokio::test]
    async fn an_ask_that_passes_its_deadline_is_refused_as_not_answered_in_time() {
        let slow = testing::Slow {
            inner: Arc::new(fake(&[template("Trilogy-Care/portal")])),
            delay: std::time::Duration::from_millis(300),
        };
        let until = tokio::time::Instant::now() + std::time::Duration::from_millis(30);
        let started = std::time::Instant::now();
        let Refusal { why, field, .. } = ask_vims(Arc::new(slow), ask(), until)
            .await
            .expect_err("refused");
        assert!(why.contains("did not answer in time"), "{why}");
        assert_eq!(field, Some("on"));
        assert!(started.elapsed() < std::time::Duration::from_millis(250));
    }

    #[tokio::test]
    async fn the_asks_for_four_calls_run_together_inside_one_limit() {
        let mut gated = ask();
        gated.gate_template = Some("gate".into());
        let slow = testing::Slow {
            inner: Arc::new(by_template(template("Trilogy-Care/portal"))),
            delay: std::time::Duration::from_millis(1000),
        };
        // Four calls (login, template, gate, profile) of 1 s one after the other would take
        // 4 s, and any one run after another takes 2 s, so 1.75 s holds only if all run
        // together, with 750 ms left for a busy runner to start the four.
        let until = tokio::time::Instant::now() + std::time::Duration::from_millis(1750);
        assert_eq!(ask_vims(Arc::new(slow), gated, until).await, Ok(()));
    }

    #[tokio::test]
    async fn a_change_of_templates_is_refused_for_a_template_with_no_vcpu() {
        let mut change = ask();
        change.login = None;
        assert_eq!(
            refusal(fake(&[no_vcpu("Trilogy-Care/portal")]), &change).await,
            (
                "cannot change the vims templates: the template gives no vCPU, so its room cannot be counted"
                    .to_owned(),
                Some("template")
            )
        );
    }

    #[tokio::test]
    async fn a_change_of_templates_asks_nothing_of_the_login_and_leads_with_the_change() {
        let mut change = ask();
        change.login = None;
        // Vims has no logins or profile scripted: a `github` or `profile show` call would fail
        // the ask, and the calls are checked below.
        let fake = FakeVims::new();
        fake.on("templates show", template("Trilogy-Care/portal"));
        let vims = Arc::new(fake);
        let until = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        assert_eq!(ask_vims(vims.clone(), change.clone(), until).await, Ok(()));
        assert!(
            vims.calls()
                .iter()
                .all(|call| call.command() == "templates show"),
            "a change asks of neither the login nor the profile: {:?}",
            vims.calls()
        );
        let retired = FakeVims::new();
        retired.on("templates show", retired_template("Trilogy-Care/portal"));
        assert_eq!(
            refusal(retired, &change).await,
            (
                "cannot change the vims templates: the template is retired".to_owned(),
                Some("template")
            )
        );
        let slow = testing::Slow {
            inner: Arc::new(FakeVims::new()),
            delay: std::time::Duration::from_millis(300),
        };
        let until = tokio::time::Instant::now() + std::time::Duration::from_millis(30);
        let Refusal { why, field, .. } = ask_vims(Arc::new(slow), change.clone(), until)
            .await
            .expect_err("refused");
        assert!(
            why.starts_with("cannot change the vims templates: "),
            "{why}"
        );
        assert!(why.contains("did not answer in time"), "{why}");
        assert_eq!(field, Some("template"));
        let (why, field) = refusal(FakeVims::new(), &change).await;
        assert!(
            why.starts_with("cannot change the vims templates: "),
            "{why}"
        );
        assert_eq!(field, Some("template"));
        assert_eq!(change.lead(), "cannot change the vims templates");
        assert_eq!(ask().lead(), "cannot turn vims on");
    }

    #[test]
    fn the_field_keys_are_the_names_the_settings_json_gives_the_fields() {
        assert_eq!(field::OWNERS, "owners");
        assert_eq!(field::LOGIN, "login");
        assert_eq!(field::VCPU_LIMIT, "vcpu_limit");
        assert_eq!(field::ON, "on");
        assert_eq!(field::PAUSED, "paused");
        assert_eq!(field::TEMPLATE, "template");
        assert_eq!(field::GATE_TEMPLATE, "gate_template");
        assert_eq!(field::FACTORY, "factory");
        assert_eq!(field::KIND, "kind");
        let plain = Refusal::of("no", None);
        assert_eq!((plain.why.as_str(), plain.field), ("no", None));
    }

    #[test]
    fn a_name_is_listed_without_case_and_untrimmed() {
        let listed = ["Acme".to_owned(), " Other ".to_owned()];
        assert!(owner_listed(&listed, "acme"));
        assert!(owner_listed(&listed, "OTHER"));
        assert!(!owner_listed(&listed, "third"));
        assert!(!owner_listed(&[], "acme"));
    }

    #[tokio::test]
    async fn a_vims_that_cannot_be_asked_is_refused_without_its_error_text() {
        let fake = fake(&[Reply::refused(
            "PRECONDITION_FAILED",
            "token tok_secret rejected",
        )]);
        let (why, field) = refusal(fake, &ask()).await;
        assert!(why.contains("Vims could not be asked"), "{why}");
        assert!(!why.contains("tok_secret"), "{why}");
        assert_eq!(field, Some("on"));
        let none = FakeVims::new();
        let (why, field) = refusal(none, &ask()).await;
        assert!(why.contains("Vims could not be asked"), "{why}");
        assert_eq!(field, Some("on"));
    }

    fn held_with(owners: &[&str], login: &str) -> SharedSettings {
        let mut held = SharedSettings::default();
        held.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                owners: owners.iter().map(|o| (*o).to_owned()).collect(),
                login: login.into(),
                vcpu_limit: 8,
                relay: false,
            }),
        );
        held
    }

    #[test]
    fn the_owners_and_login_are_the_held_settings_or_the_defaults() {
        let none = SharedSettings::default();
        assert!(owners(&none).is_empty());
        assert_eq!(fleet_login(&none), "");
        let held = held_with(&["Acme", "Other"], "robot");
        assert_eq!(owners(&held), ["Acme", "Other"]);
        assert_eq!(fleet_login(&held), "robot");
    }

    #[tokio::test]
    async fn a_repo_is_allowed_when_its_owner_is_listed_in_any_case() {
        let held = held_with(&["acme"], "robot");
        assert!(allowed(&held, "https://github.com/ACME/portal.git"));
        assert!(!allowed(&held, "https://github.com/rawphp/portal"));
        assert!(!allowed(&held, "https://example.invalid/acme/portal.git"));
        assert_eq!(
            owner_of("git@github.com:Acme/portal.git").as_deref(),
            Some("Acme")
        );
        assert_eq!(owner_of("https://example.invalid/acme/portal"), None);
    }

    #[test]
    fn a_repo_is_on_github_whatever_its_owner_and_a_repo_elsewhere_is_not() {
        assert!(on_github("https://github.com/ACME/portal.git"));
        assert!(on_github("https://github.com/rawphp/portal"));
        assert!(!on_github("https://example.invalid/acme/portal.git"));
        assert_eq!(
            NOT_ON_GITHUB,
            "cannot run a repo that is not on GitHub on vims"
        );
    }
}
