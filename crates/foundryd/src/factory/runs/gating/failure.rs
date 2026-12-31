pub(in crate::factory) const MERGE_COMMAND: &str = "merge";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::factory) enum Kind {
    Command,
    Conflict,
    Checks,
    Review,
    Receipt,
}

impl Kind {
    pub(in crate::factory) fn name(self) -> &'static str {
        match self {
            Kind::Command => "command",
            Kind::Conflict => "conflict",
            Kind::Checks => "checks",
            Kind::Review => "review",
            Kind::Receipt => "receipt",
        }
    }

    pub(in crate::factory) fn of(name: &str) -> Option<Kind> {
        [
            Kind::Command,
            Kind::Conflict,
            Kind::Checks,
            Kind::Review,
            Kind::Receipt,
        ]
        .into_iter()
        .find(|kind| kind.name() == name)
    }

    pub(in crate::factory) fn fails_the_gate(self) -> bool {
        match self {
            Kind::Command | Kind::Conflict | Kind::Checks | Kind::Receipt => true,
            Kind::Review => false,
        }
    }
}
