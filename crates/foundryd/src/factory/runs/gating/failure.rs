pub(in crate::factory) const MERGE_COMMAND: &str = "merge";

macro_rules! kinds {
    ($($kind:ident = $name:literal;)+) => {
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
        }

        #[cfg(all(test, not(macos_check)))]
        pub(in crate::factory) const EVERY: &[Kind] = &[$(Kind::$kind),+];
    };
}

kinds! {
    Command = "command";
    Conflict = "conflict";
    Checks = "checks";
    Review = "review";
    Receipt = "receipt";
}
