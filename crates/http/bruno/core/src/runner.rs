/// Backend used to execute a loaded request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runner {
    /// Prefer Bruno CLI for saved `.bru` requests and fall back to the native runner
    /// for edited, prompt-variable, or OpenAPI requests.
    #[default]
    Auto,
    /// Require Bruno CLI. Requests that cannot safely be represented by `bru run`
    /// are rejected instead of silently using different semantics.
    Bruno,
    /// Always use rtui's built-in reqwest runner.
    Native,
}

/// JavaScript sandbox passed to Bruno CLI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BrunoSandbox {
    /// Bruno's restricted sandbox; no filesystem or external npm package access.
    #[default]
    Safe,
    /// Bruno developer sandbox. Only enable for trusted collections.
    Developer,
}

impl BrunoSandbox {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Developer => "developer",
        }
    }
}
