pub(in crate::factory) const MERGE_COMMAND: &str = "merge";

macro_rules! kinds {
    ($($kind:ident = $name:literal, fails_the_gate: $fails:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(in crate::factory) enum Kind {
            $($kind,)+
        }

        impl Kind {
            pub(in crate::factory) fn name(self) -> &'static str {
                match self {
                    $(Kind::$kind => $name,)+
                }
            }

            pub(in crate::factory) fn of(name: &str) -> Option<Kind> {
                match name {
                    $($name => Some(Kind::$kind),)+
                    _ => None,
                }
            }

            pub(in crate::factory) fn fails_the_gate(self) -> bool {
                match self {
                    $(Kind::$kind => $fails,)+
                }
            }
        }

        #[cfg(all(test, not(macos_check)))]
        pub(in crate::factory) const EVERY: &[Kind] = &[$(Kind::$kind),+];
    };
}

kinds! {
    Command = "command", fails_the_gate: true;
    Conflict = "conflict", fails_the_gate: true;
    Checks = "checks", fails_the_gate: true;
    Review = "review", fails_the_gate: false;
    Receipt = "receipt", fails_the_gate: true;
}
