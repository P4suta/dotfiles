use anyhow::Result;

#[derive(Debug, Default)]
pub struct Checks {
    inner: platform::checks::Checks,
}

/// How many of the slower native checks one run includes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Breadth {
    /// The unit and binary tests without the rendering of every profile, which `just push-check` runs.
    Fast,
    /// Every test target and the rendering of every profile, which `just check` and `just campaign` run.
    Complete,
}

impl Breadth {
    /// The name of the Rust test stage and the `cargo test` arguments that select its targets.
    #[must_use]
    pub const fn tests(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Fast => ("rust.unit-tests", &["--lib", "--bins"]),
            Self::Complete => ("rust.tests", &["--all-targets"]),
        }
    }

    /// Whether the run renders every profile, which takes most of a minute.
    #[must_use]
    pub const fn renders_profiles(self) -> bool {
        matches!(self, Self::Complete)
    }
}

impl Checks {
    pub fn run<T>(&mut self, name: &str, check: impl FnOnce() -> Result<T>) {
        let public = crate::phase_evidence::public_label(name);
        self.inner.run(&public, || {
            check().map_err(|error| crate::phase_evidence::private_failure(name, error))
        });
    }

    /// Reports every selected failure after all independent checks finish.
    ///
    /// # Errors
    ///
    /// Refuses any failed check and keeps active proof diagnostics in their private evidence scope.
    pub fn finish(self) -> Result<()> {
        self.inner.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::Breadth;

    #[test]
    fn only_a_complete_run_selects_integration_tests_and_renders_profiles() {
        let (_, fast) = Breadth::Fast.tests();
        let (_, complete) = Breadth::Complete.tests();
        assert_eq!(fast, ["--lib", "--bins"]);
        assert_eq!(complete, ["--all-targets"]);
        assert!(!Breadth::Fast.renders_profiles());
        assert!(Breadth::Complete.renders_profiles());
    }
}
