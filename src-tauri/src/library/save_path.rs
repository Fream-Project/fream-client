//! Save entries: places on this machine whose content is synchronised with the cloud, see `savegame`
//!
//! A game and the execution plan of its executor each define a list of entries (name, path with placeholders,
//! folder or file, binding). They are combined by name, `effective_entries`, their placeholders are resolved with
//! the same code as the plan's steps, built-in placeholders plus the plan's path variables, and every path is
//! checked before anything is zipped or unpacked there, `resolve_entries`: absolute, no `..`, strictly inside the
//! game folder, the prefix or the home folder, and no two entries overlapping, this is the only place where save
//! paths are resolved

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use crate::library::execution::{ExecutionContext, ExecutionPlan, ExecutionRunner, PlanErrorDetail};

/// Who shares the cloud archive of an entry
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SaveBinding {
    /// All executors of the game with an entry of this name
    #[default]
    Game,
    /// All executors of the game with the same share key, none set: the executor ID
    Group,
    /// All games of all executors with the same share key
    Global,
}

impl SaveBinding {
    /// Name as the server uses it
    ///
    /// # Returns
    /// Binding name
    pub fn as_str(self) -> &'static str {
        match self {
            SaveBinding::Game => "GAME",
            SaveBinding::Group => "GROUP",
            SaveBinding::Global => "GLOBAL",
        }
    }
}

/// File or folder entry
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SaveEntryKind {
    #[default]
    Directory,
    File,
}

impl SaveEntryKind {
    /// Name as the server uses it
    ///
    /// # Returns
    /// Kind name
    pub fn as_str(self) -> &'static str {
        match self {
            SaveEntryKind::Directory => "DIRECTORY",
            SaveEntryKind::File => "FILE",
        }
    }
}

/// How the plan's entries combine with the game's
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SaveEntriesMode {
    /// Both apply, a plan entry with the name of a game entry replaces only that one
    #[default]
    Merge,
    /// Only the plan's entries apply
    Replace,
}

/// One save entry as defined at a game or in a plan, server: `SaveEntry`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveEntry {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub kind: SaveEntryKind,
    #[serde(default)]
    pub binding: SaveBinding,
    #[serde(default)]
    pub share_key: Option<String>,
    #[serde(default)]
    pub per_device: bool,
}

/// Where an effective entry comes from
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EntrySource {
    Game,
    Plan,
}

/// Save entry with resolved path and slot
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveEntry {
    pub entry: SaveEntry,
    pub source: EntrySource,
}

/// The entries that apply to a game with `plan`, no plan: no executor chosen, only the game's entries
///
/// # Arguments
/// * `game` - &[SaveEntry]
/// * `plan` - Option<&ExecutionPlan>
///
/// # Returns
/// Vec<EffectiveEntry>
pub fn effective_entries(game: &[SaveEntry], plan: Option<&ExecutionPlan>) -> Vec<EffectiveEntry> {
    let plan_entries: &[SaveEntry] = plan.map(|p| p.save_entries.as_slice()).unwrap_or(&[]);
    let as_effective = |entry: &SaveEntry, source| EffectiveEntry { entry: entry.clone(), source };
    if plan.map(|p| p.save_entries_mode) == Some(SaveEntriesMode::Replace) {
        return plan_entries.iter().map(|e| as_effective(e, EntrySource::Plan)).collect();
    }
    let mut result: Vec<EffectiveEntry> = game
        .iter()
        .map(|game_entry| match plan_entries.iter().find(|p| p.name == game_entry.name) {
            Some(plan_entry) => as_effective(plan_entry, EntrySource::Plan),
            None => as_effective(game_entry, EntrySource::Game),
        })
        .collect();
    for plan_entry in plan_entries {
        if !game.iter().any(|g| g.name == plan_entry.name) {
            result.push(as_effective(plan_entry, EntrySource::Plan));
        }
    }
    result
}

/// Identity of an entry's cloud archive, without the owning game, the sync lists the archives of one game, so GAME
/// and GROUP archives of other games never show up
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSlot {
    pub binding: SaveBinding,
    pub share_key: Option<String>,
    pub entry_name: String,
    /// Device of a per-device entry
    pub device_id: Option<String>,
}

impl SaveSlot {
    /// Key of the entry in the local state
    ///
    /// # Returns
    /// Binding, slot and name
    pub fn key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.binding.as_str(),
            self.share_key.as_deref().unwrap_or(""),
            self.entry_name,
            self.device_id.as_deref().unwrap_or("")
        )
    }
}

/// Why an entry cannot be synchronised. Sent to the UI as data, texts: i18n `game_page.saves.error.*`
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum SaveEntryError {
    /// A placeholder the executor's plan does not define, e.g. `{USER_HOME}` with a plan without it
    UnknownPlaceholder { placeholder: String },
    /// `{PREFIX_PATH}` with a plan, or no executor without prefix
    PrefixDisabled { placeholder: String },
    NotAbsolute { path: String },
    ParentSegment { path: String },
    /// Not inside the game folder, the prefix or the home folder
    OutsideRoots { path: String },
    /// The game folder, prefix or home folder itself
    IsRoot { path: String },
    /// Lies inside another entry or contains it, both would write the same files
    Overlap { other: String },
    /// GROUP / GLOBAL entry without an executor chosen
    NeedsExecutor,
    MissingShareKey,
}

/// An effective entry with its resolved path and archive, or why it cannot be used
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedEntry {
    pub name: String,
    pub source: EntrySource,
    pub kind: SaveEntryKind,
    pub binding: SaveBinding,
    /// Share key in effect, GROUP without key: the executor ID
    pub share_key: Option<String>,
    pub per_device: bool,
    /// The path as written in the game / plan
    pub template: String,
    pub path: Option<PathBuf>,
    pub slot: Option<SaveSlot>,
    pub error: Option<SaveEntryError>,
}

impl ResolvedEntry {
    /// Path and archive, if the entry can be synchronised
    ///
    /// # Returns
    /// Option<(&Path, &SaveSlot)>
    pub fn usable(&self) -> Option<(&Path, &SaveSlot)> {
        match (&self.path, &self.slot, &self.error) {
            (Some(path), Some(slot), None) => Some((path.as_path(), slot)),
            _ => None,
        }
    }
}

/// The placeholders for save paths: the plan's, built-in plus path variables or, without executor, the
/// built-in ones
///
/// # Arguments
/// * `plan` - Option<&ExecutionPlan>
/// * `ctx` - &ExecutionContext
///
/// # Returns
/// HashMap<String, String>
pub fn save_variables(plan: Option<&ExecutionPlan>, ctx: &ExecutionContext) -> HashMap<String, String> {
    match plan {
        Some(plan) => ExecutionRunner::plan_variables(plan, ctx),
        None => {
            let mut vars = ctx.to_variable_map();
            if ctx.prefix_path.is_none() {
                vars.insert(crate::library::execution::INTERNAL_PREFIX_DISABLED_KEY.to_string(), String::new());
            }
            vars
        }
    }
}

/// The folders save entries may lie in: game folder, prefix, home folder
///
/// # Arguments
/// * `ctx` - &ExecutionContext
///
/// # Returns
/// Vec<PathBuf>
pub fn allowed_roots(ctx: &ExecutionContext) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    roots.extend(ctx.game_dir.clone());
    roots.extend(ctx.prefix_path.clone());
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            roots.push(PathBuf::from(home));
        }
    }
    roots.into_iter().filter_map(|r| normalize(&r).ok()).collect()
}

/// `path` without `.` components and double separators. Fails for relative paths and `..`.
///
/// # Arguments
/// * `path` - &Path
///
/// # Returns
/// Result<PathBuf, SaveEntryError>
///
/// # Errors
/// Err with the reason when it fails
pub fn normalize(path: &Path) -> Result<PathBuf, SaveEntryError> {
    if !path.is_absolute() {
        return Err(SaveEntryError::NotAbsolute { path: path.to_string_lossy().into_owned() });
    }
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(p) => result.push(p.as_os_str()),
            Component::RootDir => result.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(SaveEntryError::ParentSegment { path: path.to_string_lossy().into_owned() })
            }
            Component::Normal(part) => result.push(part),
        }
    }
    Ok(result)
}

/// Helper Method: Slot of an entry for this executor and device
///
/// # Arguments
/// * `entry` - entry
/// * `executor_id` - executor, None outside a plan
/// * `device_id` - own device
///
/// # Returns
/// SaveSlot
///
/// # Errors
/// SaveEntryError when the binding needs a missing value
fn slot_for(entry: &SaveEntry, executor_id: Option<&str>, device_id: &str) -> Result<SaveSlot, SaveEntryError> {
    let explicit = entry.share_key.as_deref().map(str::trim).filter(|k| !k.is_empty()).map(str::to_string);
    let share_key = match entry.binding {
        SaveBinding::Game => None,
        SaveBinding::Group => Some(
            explicit
                .or_else(|| executor_id.map(str::trim).filter(|e| !e.is_empty()).map(str::to_lowercase))
                .ok_or(SaveEntryError::NeedsExecutor)?,
        ),
        SaveBinding::Global => {
            if executor_id.map(str::trim).filter(|e| !e.is_empty()).is_none() {
                return Err(SaveEntryError::NeedsExecutor);
            }
            Some(explicit.ok_or(SaveEntryError::MissingShareKey)?)
        }
    };
    Ok(SaveSlot {
        binding: entry.binding,
        share_key,
        entry_name: entry.name.clone(),
        device_id: entry.per_device.then(|| device_id.to_string()),
    })
}

/// Helper Method: Path of an entry, placeholders replaced, inside the allowed roots
///
/// # Arguments
/// * `template` - path with placeholders
/// * `vars` - placeholder values
/// * `roots` - allowed folders
///
/// # Returns
/// Absolute path
///
/// # Errors
/// SaveEntryError for unknown placeholders or paths outside the roots
fn resolve_path(template: &str, vars: &HashMap<String, String>, roots: &[PathBuf]) -> Result<PathBuf, SaveEntryError> {
    let replaced = ExecutionRunner::replace_placeholders(template, vars);
    match ExecutionRunner::check_unresolved(&replaced, vars, false) {
        Some(PlanErrorDetail::PrefixDisabled { placeholder }) => {
            return Err(SaveEntryError::PrefixDisabled { placeholder })
        }
        Some(PlanErrorDetail::UnknownPlaceholder { placeholder, .. })
        | Some(PlanErrorDetail::RuntimeIndexOutOfRange { placeholder, .. }) => {
            return Err(SaveEntryError::UnknownPlaceholder { placeholder })
        }
        Some(_) | None => {}
    }
    let path = normalize(Path::new(replaced.trim()))?;
    if roots.iter().any(|root| &path == root) {
        return Err(SaveEntryError::IsRoot { path: path.to_string_lossy().into_owned() });
    }
    if !roots.iter().any(|root| path.starts_with(root)) {
        return Err(SaveEntryError::OutsideRoots { path: path.to_string_lossy().into_owned() });
    }
    Ok(path)
}

/// Resolves the effective entries: path, archive and safety checks, see the module documentation
///
/// # Arguments
/// * `entries` - &[EffectiveEntry]
/// * `vars` - &HashMap<String, String>
/// * `roots` - &[PathBuf]
/// * `executor_id` - Option<&str>
/// * `device_id` - &str
///
/// # Returns
/// Vec<ResolvedEntry>
pub fn resolve_entries(
    entries: &[EffectiveEntry],
    vars: &HashMap<String, String>,
    roots: &[PathBuf],
    executor_id: Option<&str>,
    device_id: &str,
) -> Vec<ResolvedEntry> {
    let mut resolved: Vec<ResolvedEntry> = entries
        .iter()
        .map(|effective| {
            let entry = &effective.entry;
            let slot = slot_for(entry, executor_id, device_id);
            let path = resolve_path(&entry.path, vars, roots);
            let error = slot.as_ref().err().cloned().or_else(|| path.as_ref().err().cloned());
            ResolvedEntry {
                name: entry.name.clone(),
                source: effective.source,
                kind: entry.kind,
                binding: entry.binding,
                share_key: slot.as_ref().ok().and_then(|s| s.share_key.clone()),
                per_device: entry.per_device,
                template: entry.path.clone(),
                path: path.ok(),
                slot: slot.ok(),
                error,
            }
        })
        .collect();

    // Two entries writing the same files would overwrite each other's downloads
    let paths: Vec<Option<PathBuf>> = resolved
        .iter()
        .map(|r| if r.error.is_none() { r.path.clone() } else { None })
        .collect();
    for i in 0..resolved.len() {
        let Some(a) = &paths[i] else { continue };
        for (j, other) in paths.iter().enumerate() {
            if i == j {
                continue;
            }
            if let Some(b) = other {
                if a.starts_with(b) || b.starts_with(a) {
                    resolved[i].error = Some(SaveEntryError::Overlap { other: resolved[j].name.clone() });
                    break;
                }
            }
        }
    }
    resolved
}

#[cfg(test)]
#[path = "../../tests/library/save_path_test.rs"]
mod tests;
