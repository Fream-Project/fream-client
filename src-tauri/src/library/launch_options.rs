//! Start options of a game
//! Without %command% the whole text is arguments for the game
//! With %command% leading NAME=value words are env vars, other words before it wrapper programs, rest game arguments
//! Example `VAR=1 gamemoderun mangohud %command% -fullscreen`

use crate::library::execution::ExecutionRunner;

/// Stands for the normal start command of the game
pub const COMMAND_PLACEHOLDER: &str = "%command%";

/// Parsed start options of a game
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LaunchOptions {
    /// Env vars before %command%
    pub env: Vec<(String, String)>,
    /// Wrapper program with its arguments, empty for none
    pub wrapper: Vec<String>,
    /// Arguments for the game, value of {LAUNCH_OPTIONS}
    pub args: String,
}

/// Helper Method: Splits a NAME=value word
///
/// # Arguments
/// * `word` - word of the start options
///
/// # Returns
/// Name and value if the name is a valid env var name, else None
fn is_assignment(word: &str) -> Option<(String, String)> {
    let (name, value) = word.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    let valid = (first.is_ascii_alphabetic() || first == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then(|| (name.to_string(), value.to_string()))
}

impl LaunchOptions {
    /// Parses the start options text
    ///
    /// # Arguments
    /// * `raw` - text the user entered
    ///
    /// # Returns
    /// LaunchOptions with env, wrapper and args
    pub fn parse(raw: &str) -> Self {
        let Some(at) = raw.find(COMMAND_PLACEHOLDER) else {
            return Self { args: raw.trim().to_string(), ..Default::default() };
        };
        // without %command% everything is game arguments
        let before = ExecutionRunner::split_args(&raw[..at]);
        let args = raw[at + COMMAND_PLACEHOLDER.len()..].trim().to_string();

        // only leading NAME=value words are env vars, like in a shell
        let mut env = Vec::new();
        let mut words = before.into_iter().peekable();
        while let Some(assignment) = words.peek().and_then(|w| is_assignment(w)) {
            env.push(assignment);
            words.next();
        }
        Self { env, wrapper: words.collect(), args }
    }

    /// Start command run inside the wrapper programs
    ///
    /// # Arguments
    /// * `program` - start program of the game
    /// * `args` - arguments of the start program
    ///
    /// # Returns
    /// Program and arguments to run, unchanged without wrapper
    pub fn wrap(&self, program: std::path::PathBuf, args: Vec<String>) -> (std::path::PathBuf, Vec<String>) {
        let Some((first, rest)) = self.wrapper.split_first() else {
            return (program, args);
        };
        let mut wrapped: Vec<String> = rest.to_vec();
        wrapped.push(program.to_string_lossy().into_owned());
        wrapped.extend(args);
        (std::path::PathBuf::from(first), wrapped)
    }

    /// Adds the env vars to the game environment, they win over the plan
    ///
    /// # Arguments
    /// * `env` - environment of the game
    pub fn apply_env(&self, env: &mut std::collections::HashMap<String, String>) {
        for (name, value) in &self.env {
            // join LD_PRELOAD, network isolation shim must stay loaded
            match env.get(name) {
                Some(existing) if name == "LD_PRELOAD" && !existing.is_empty() && !value.is_empty() => {
                    let joined = format!("{}:{}", existing, value);
                    env.insert(name.clone(), joined);
                }
                _ => {
                    env.insert(name.clone(), value.clone());
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../../tests/library/launch_options_test.rs"]
mod tests;
