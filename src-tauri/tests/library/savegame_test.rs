use super::*;
use crate::library::save_path::{EntrySource, SaveSlot};
use std::cell::RefCell;

/// Folder removed at the end of the test
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fream-savegame-test-{}-{}", name, uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    /// Helper Method: Path below the temp folder
    ///
    /// # Arguments
    /// * `p` - relative path
    ///
    /// # Returns
    /// PathBuf
    fn join(&self, p: &str) -> PathBuf {
        self.0.join(p)
    }
}

impl Drop for TempDir {
    /// Deletes the temp folder
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Helper Method: Writes a file, folders created
///
/// # Arguments
/// * `path` - file
/// * `content` - text
fn write(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

/// Helper Method: Reads a file
///
/// # Arguments
/// * `path` - file
///
/// # Returns
/// Text
fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}


/// Decide without resolution
#[test]
fn decide_without_resolution() {
    use SyncAction::*;
    let e = EMPTY_HASH;
    // Nothing anywhere / only here
    assert_eq!(decide(e, None, None, None), UpToDate);
    assert_eq!(decide("a", None, None, None), Upload);
    // Same on both sides
    assert_eq!(decide("a", None, Some("a"), None), UpToDate);
    // Nothing here yet, or unchanged since the last sync: download
    assert_eq!(decide(e, None, Some("b"), None), Download);
    assert_eq!(decide("a", Some("a"), Some("b"), None), Download);
    // Cloud unchanged since the last sync: upload
    assert_eq!(decide("a", Some("b"), Some("b"), None), Upload);
    assert_eq!(decide("c", Some("b"), Some("b"), None), Upload);
    // Both changed, or never synced and different
    assert_eq!(decide("a", Some("x"), Some("b"), None), Conflict);
    assert_eq!(decide("a", None, Some("b"), None), Conflict);
}

/// Decide with resolution
#[test]
fn decide_with_resolution() {
    use SyncAction::*;
    assert_eq!(decide("a", Some("x"), Some("b"), Some(SaveResolution::Local)), Upload);
    assert_eq!(decide("a", Some("x"), Some("b"), Some(SaveResolution::Cloud)), Download);
    assert_eq!(decide("a", Some("x"), Some("a"), Some(SaveResolution::Local)), UpToDate);
    assert_eq!(decide("a", None, None, Some(SaveResolution::Cloud)), UpToDate, "nothing in the cloud to take");
    assert_eq!(decide(EMPTY_HASH, None, None, Some(SaveResolution::Local)), UpToDate);
    assert_eq!(decide("a", Some("x"), Some("b"), Some(SaveResolution::Skip)), Conflict, "skip decides nothing");
}


/// Hash of folders and files
#[test]
fn hash_of_folders_and_files() {
    let dir = TempDir::new("hash");
    let saves = dir.join("saves");
    assert_eq!(content_hash(&saves, SaveEntryKind::Directory).unwrap(), EMPTY_HASH, "missing folder");
    std::fs::create_dir_all(saves.join("empty/sub")).unwrap();
    assert_eq!(content_hash(&saves, SaveEntryKind::Directory).unwrap(), EMPTY_HASH, "only empty folders");

    write(&saves.join("a.sav"), "one");
    let first = content_hash(&saves, SaveEntryKind::Directory).unwrap();
    assert_ne!(first, EMPTY_HASH);
    assert_eq!(content_hash(&saves, SaveEntryKind::Directory).unwrap(), first, "stable");

    std::fs::rename(saves.join("a.sav"), saves.join("b.sav")).unwrap();
    assert_ne!(content_hash(&saves, SaveEntryKind::Directory).unwrap(), first, "a rename is a change");

    // "ab" + "c" must differ from "a" + "bc", file boundaries count
    let x = dir.join("x");
    write(&x.join("1"), "ab");
    write(&x.join("2"), "c");
    let y = dir.join("y");
    write(&y.join("1"), "a");
    write(&y.join("2"), "bc");
    assert_ne!(content_hash(&x, SaveEntryKind::Directory).unwrap(), content_hash(&y, SaveEntryKind::Directory).unwrap());

    let file = dir.join("Config.json");
    assert_eq!(content_hash(&file, SaveEntryKind::File).unwrap(), EMPTY_HASH);
    write(&file, "{}");
    assert_eq!(content_hash(&file, SaveEntryKind::File).unwrap(), format!("{:x}", md5::compute("{}")));
    // A folder where a file is expected counts as nothing
    assert_eq!(content_hash(&saves, SaveEntryKind::File).unwrap(), EMPTY_HASH);
}

/// Folder round trip replaces the content
#[test]
fn folder_round_trip_replaces_the_content() {
    let dir = TempDir::new("dir");
    let source = dir.join("source");
    write(&source.join("slot1/save.dat"), "progress");
    write(&source.join(".hidden"), "h");
    let zip = pack(&source, SaveEntryKind::Directory).unwrap();

    let target = dir.join("nested/target");
    write(&target.join("stale.dat"), "old");
    unpack(&zip, &target, SaveEntryKind::Directory).unwrap();
    assert_eq!(read(&target.join("slot1/save.dat")), "progress");
    assert_eq!(read(&target.join(".hidden")), "h");
    assert!(!target.join("stale.dat").exists(), "the old content is gone");
    assert_eq!(
        content_hash(&target, SaveEntryKind::Directory).unwrap(),
        content_hash(&source, SaveEntryKind::Directory).unwrap()
    );
    // No temporary folders are left next to it
    let leftovers: Vec<_> = std::fs::read_dir(dir.join("nested")).unwrap().filter_map(|e| e.ok()).collect();
    assert_eq!(leftovers.len(), 1);

    // An empty archive empties the folder
    let empty = pack(&dir.join("missing"), SaveEntryKind::Directory).unwrap();
    unpack(&empty, &target, SaveEntryKind::Directory).unwrap();
    assert!(target.is_dir());
    assert_eq!(content_hash(&target, SaveEntryKind::Directory).unwrap(), EMPTY_HASH);
}

/// File round trip leaves the folder alone
#[test]
fn file_round_trip_leaves_the_folder_alone() {
    let dir = TempDir::new("file");
    let source = dir.join("a/Config.json");
    write(&source, "{\"a\":1}");
    let zip = pack(&source, SaveEntryKind::File).unwrap();

    let target = dir.join("prefix/Config.json");
    write(&dir.join("prefix/bis/system/firmware.nca"), "firmware");
    write(&target, "{\"old\":true}");
    unpack(&zip, &target, SaveEntryKind::File).unwrap();
    assert_eq!(read(&target), "{\"a\":1}");
    assert_eq!(read(&dir.join("prefix/bis/system/firmware.nca")), "firmware", "siblings untouched");
    let names: Vec<String> = std::fs::read_dir(dir.join("prefix"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "no temp file left: {:?}", names);

    // Empty archive: the file is removed
    let empty = pack(&dir.join("none.json"), SaveEntryKind::File).unwrap();
    unpack(&empty, &target, SaveEntryKind::File).unwrap();
    assert!(!target.exists());
}

/// Unpack skips names leaving the folder
#[test]
fn unpack_skips_names_leaving_the_folder() {
    let dir = TempDir::new("slip");
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("../escaped.txt", options).unwrap();
        zip.write_all(b"bad").unwrap();
        zip.start_file("/abs.txt", options).unwrap();
        zip.write_all(b"bad").unwrap();
        zip.start_file("ok.txt", options).unwrap();
        zip.write_all(b"good").unwrap();
        zip.finish().unwrap();
    }
    let target = dir.join("inside/saves");
    unpack(&buffer.into_inner(), &target, SaveEntryKind::Directory).unwrap();
    assert_eq!(read(&target.join("ok.txt")), "good");
    assert!(!dir.join("inside/escaped.txt").exists());
    assert!(!dir.join("escaped.txt").exists());
}

/// Broken zip keeps the old content
#[test]
fn broken_zip_keeps_the_old_content() {
    let dir = TempDir::new("broken");
    let target = dir.join("saves");
    write(&target.join("keep.dat"), "keep");
    assert!(unpack(b"not a zip", &target, SaveEntryKind::Directory).is_err());
    assert_eq!(read(&target.join("keep.dat")), "keep");
}


/// The server's archive store in memory, several "devices" can share one
#[derive(Default)]
struct FakeCloud {
    versions: RefCell<Vec<(RemoteVersion, Vec<u8>)>>,
    clock: RefCell<u32>,
    fail_list: bool,
    uploads: RefCell<u32>,
}

impl FakeCloud {
    /// Helper Method: Newest version of a slot in the fake cloud
    ///
    /// # Arguments
    /// * `slot_key` - slot
    ///
    /// # Returns
    /// Version, None if none
    fn newest(&self, slot_key: &str) -> Option<RemoteVersion> {
        self.versions
            .borrow()
            .iter()
            .filter(|(v, _)| slot_of(v) == slot_key)
            .max_by(|a, b| a.0.modified.cmp(&b.0.modified))
            .map(|(v, _)| v.clone())
    }
}

/// Helper Method: Slot key of a version
///
/// # Arguments
/// * `v` - version
///
/// # Returns
/// Slot key
fn slot_of(v: &RemoteVersion) -> String {
    SaveSlot {
        binding: v.binding,
        share_key: v.share_key.clone(),
        entry_name: v.entry_name.clone(),
        device_id: v.slot_device_id.clone(),
    }
    .key()
}

impl SaveCloud for FakeCloud {
    /// Versions of the fake cloud
    ///
    /// # Returns
    /// List of versions
    ///
    /// # Errors
    /// never
    async fn list(&self) -> Result<Vec<RemoteVersion>, String> {
        if self.fail_list {
            return Err("network error: offline".into());
        }
        Ok(self.versions.borrow().iter().map(|(v, _)| v.clone()).collect())
    }

    /// Version bytes of the fake cloud
    ///
    /// # Arguments
    /// * `version_id` - version
    ///
    /// # Returns
    /// Zip bytes
    ///
    /// # Errors
    /// Err for unknown versions
    async fn download(&self, version_id: &str) -> Result<Vec<u8>, String> {
        self.versions
            .borrow()
            .iter()
            .find(|(v, _)| v.id == version_id)
            .map(|(_, bytes)| bytes.clone())
            .ok_or_else(|| "not found".into())
    }

    /// Stores a version in the fake cloud
    ///
    /// # Arguments
    /// * `upload` - entry data
    /// * `zip` - zip bytes
    ///
    /// # Returns
    /// Ok
    ///
    /// # Errors
    /// never
    async fn upload(&self, upload: &Upload, zip: Vec<u8>) -> Result<(), String> {
        let mut clock = self.clock.borrow_mut();
        *clock += 1;
        *self.uploads.borrow_mut() += 1;
        self.versions.borrow_mut().push((
            RemoteVersion {
                id: uuid::Uuid::new_v4().to_string(),
                binding: upload.slot.binding,
                share_key: upload.slot.share_key.clone(),
                entry_name: upload.slot.entry_name.clone(),
                slot_device_id: upload.slot.device_id.clone(),
                kind: upload.kind,
                modified: format!("2026-11-16T10:00:{:02}", *clock),
                checksum: Some(upload.checksum.clone()),
                device_name: Some("Test Device".into()),
            },
            zip,
        ));
        Ok(())
    }
}

/// Helper Method: Resolved entry
///
/// # Arguments
/// * `name` - entry name
/// * `path` - local path
/// * `kind` - file or folder
/// * `slot` - slot
///
/// # Returns
/// ResolvedEntry
fn resolved(name: &str, path: &Path, kind: SaveEntryKind, slot: SaveSlot) -> ResolvedEntry {
    ResolvedEntry {
        name: name.into(),
        source: EntrySource::Game,
        kind,
        binding: slot.binding,
        share_key: slot.share_key.clone(),
        per_device: slot.device_id.is_some(),
        template: "{GAME_DIR}/x".into(),
        path: Some(path.to_path_buf()),
        slot: Some(slot),
        error: None,
    }
}

/// Helper Method: Game slot of an entry
///
/// # Arguments
/// * `name` - entry name
///
/// # Returns
/// SaveSlot
fn game_slot(name: &str) -> SaveSlot {
    SaveSlot { binding: SaveBinding::Game, share_key: None, entry_name: name.into(), device_id: None }
}

type State = BTreeMap<String, EntrySyncState>;

/// Helper Method: Syncs entries without conflict choices
///
/// # Arguments
/// * `cloud` - fake cloud
/// * `entries` - entries
/// * `state` - local state
/// * `phase` - phase
///
/// # Returns
/// Status per entry
async fn run(cloud: &FakeCloud, entries: &[ResolvedEntry], state: &mut State, phase: SyncPhase) -> Vec<EntrySyncStatus> {
    run_with(cloud, entries, state, phase, &[]).await
}

/// Helper Method: Syncs entries with conflict choices
///
/// # Arguments
/// * `cloud` - fake cloud
/// * `entries` - entries
/// * `state` - local state
/// * `phase` - phase
/// * `resolutions` - choice per entry
///
/// # Returns
/// Status per entry
async fn run_with(
    cloud: &FakeCloud,
    entries: &[ResolvedEntry],
    state: &mut State,
    phase: SyncPhase,
    resolutions: &[(&str, SaveResolution)],
) -> Vec<EntrySyncStatus> {
    let resolutions: HashMap<String, SaveResolution> = resolutions.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    sync_entries(cloud, entries, state, phase, &resolutions).await.entries.into_iter().map(|e| e.status).collect()
}

/// Helper Method: Status is a conflict
///
/// # Arguments
/// * `status` - status
/// * `expect_pending` - conflict still open
///
/// # Returns
/// true if it matches
fn is_conflict(status: &EntrySyncStatus, expect_pending: bool) -> bool {
    matches!(status, EntrySyncStatus::Conflict { pending, .. } if *pending == expect_pending)
}

/// Two devices hand a save back and forth
#[tokio::test]
async fn two_devices_hand_a_save_back_and_forth() {
    let pc = TempDir::new("pc");
    let deck = TempDir::new("deck");
    let cloud = FakeCloud::default();
    let pc_entry = [resolved("saves", &pc.join("saves"), SaveEntryKind::Directory, game_slot("saves"))];
    let deck_entry = [resolved("saves", &deck.join("saves"), SaveEntryKind::Directory, game_slot("saves"))];
    let (mut pc_state, mut deck_state) = (State::new(), State::new());

    // Nothing anywhere
    assert_eq!(run(&cloud, &pc_entry, &mut pc_state, SyncPhase::BeforeStart).await, vec![EntrySyncStatus::UpToDate]);
    // PC plays and saves, the end uploads
    write(&pc.join("saves/slot.dat"), "level 1");
    assert_eq!(run(&cloud, &pc_entry, &mut pc_state, SyncPhase::AfterEnd).await, vec![EntrySyncStatus::Uploaded]);
    // The Deck has nothing yet: download before its start
    assert_eq!(run(&cloud, &deck_entry, &mut deck_state, SyncPhase::BeforeStart).await, vec![EntrySyncStatus::Downloaded]);
    assert_eq!(read(&deck.join("saves/slot.dat")), "level 1");
    // The Deck plays on
    write(&deck.join("saves/slot.dat"), "level 2");
    assert_eq!(run(&cloud, &deck_entry, &mut deck_state, SyncPhase::AfterEnd).await, vec![EntrySyncStatus::Uploaded]);
    // The PC, unchanged since its sync gets level 2
    assert_eq!(run(&cloud, &pc_entry, &mut pc_state, SyncPhase::BeforeStart).await, vec![EntrySyncStatus::Downloaded]);
    assert_eq!(read(&pc.join("saves/slot.dat")), "level 2");
    // Nothing changed: no upload
    assert_eq!(run(&cloud, &pc_entry, &mut pc_state, SyncPhase::AfterEnd).await, vec![EntrySyncStatus::UpToDate]);
    assert_eq!(*cloud.uploads.borrow(), 2);
}

/// Conflict before start waits for a decision
#[tokio::test]
async fn conflict_before_start_waits_for_a_decision() {
    let pc = TempDir::new("pc");
    let deck = TempDir::new("deck");
    let cloud = FakeCloud::default();
    let pc_entry = [resolved("saves", &pc.join("saves"), SaveEntryKind::Directory, game_slot("saves"))];
    let deck_entry = [resolved("saves", &deck.join("saves"), SaveEntryKind::Directory, game_slot("saves"))];
    let (mut pc_state, mut deck_state) = (State::new(), State::new());

    write(&pc.join("saves/s"), "base");
    run(&cloud, &pc_entry, &mut pc_state, SyncPhase::AfterEnd).await;
    run(&cloud, &deck_entry, &mut deck_state, SyncPhase::BeforeStart).await;
    // Both play offline from the same base
    write(&pc.join("saves/s"), "pc progress");
    write(&deck.join("saves/s"), "deck progress");
    run(&cloud, &deck_entry, &mut deck_state, SyncPhase::AfterEnd).await;

    let status = run(&cloud, &pc_entry, &mut pc_state, SyncPhase::BeforeStart).await;
    assert!(is_conflict(&status[0], false), "{:?}", status);
    assert_eq!(read(&pc.join("saves/s")), "pc progress", "nothing decided, nothing changed");

    // Decision "cloud": the Deck's progress replaces the PC's
    let status = run_with(&cloud, &pc_entry, &mut pc_state, SyncPhase::BeforeStart, &[("saves", SaveResolution::Cloud)]).await;
    assert_eq!(status, vec![EntrySyncStatus::Downloaded]);
    assert_eq!(read(&pc.join("saves/s")), "deck progress");
}

/// Keep local uploads and skip marks the conflict
#[tokio::test]
async fn keep_local_uploads_and_skip_marks_the_conflict() {
    let pc = TempDir::new("pc");
    let deck = TempDir::new("deck");
    let cloud = FakeCloud::default();
    let pc_entry = [resolved("saves", &pc.join("saves"), SaveEntryKind::Directory, game_slot("saves"))];
    let deck_entry = [resolved("saves", &deck.join("saves"), SaveEntryKind::Directory, game_slot("saves"))];
    let (mut pc_state, mut deck_state) = (State::new(), State::new());

    write(&pc.join("saves/s"), "base");
    run(&cloud, &pc_entry, &mut pc_state, SyncPhase::AfterEnd).await;
    run(&cloud, &deck_entry, &mut deck_state, SyncPhase::BeforeStart).await;
    write(&pc.join("saves/s"), "pc");
    write(&deck.join("saves/s"), "deck");
    run(&cloud, &deck_entry, &mut deck_state, SyncPhase::AfterEnd).await;

    // "Start without sync", or no answer from a Remote Play viewer
    let status = run_with(&cloud, &pc_entry, &mut pc_state, SyncPhase::BeforeStart, &[("saves", SaveResolution::Skip)]).await;
    assert_eq!(status, vec![EntrySyncStatus::Skipped]);
    assert!(pc_state.values().next().unwrap().conflict_pending);
    // After the game: marked, NOT uploaded, the Deck's progress stays in the cloud
    write(&pc.join("saves/s"), "pc more");
    let uploads = *cloud.uploads.borrow();
    let status = run(&cloud, &pc_entry, &mut pc_state, SyncPhase::AfterEnd).await;
    assert!(is_conflict(&status[0], true), "{:?}", status);
    assert_eq!(*cloud.uploads.borrow(), uploads);
    // Next start asks again
    let status = run(&cloud, &pc_entry, &mut pc_state, SyncPhase::BeforeStart).await;
    assert!(is_conflict(&status[0], false), "{:?}", status);
    // "Keep local": uploaded, mark gone, the Deck downloads it next time
    let status = run_with(&cloud, &pc_entry, &mut pc_state, SyncPhase::Manual, &[("saves", SaveResolution::Local)]).await;
    assert_eq!(status, vec![EntrySyncStatus::Uploaded]);
    assert!(!pc_state.values().next().unwrap().conflict_pending);
    let status = run(&cloud, &deck_entry, &mut deck_state, SyncPhase::BeforeStart).await;
    assert_eq!(status, vec![EntrySyncStatus::Downloaded]);
    assert_eq!(read(&deck.join("saves/s")), "pc more");
}

/// Conflict after the end is marked not uploaded
#[tokio::test]
async fn conflict_after_the_end_is_marked_not_uploaded() {
    let pc = TempDir::new("pc");
    let deck = TempDir::new("deck");
    let cloud = FakeCloud::default();
    let pc_entry = [resolved("saves", &pc.join("saves"), SaveEntryKind::Directory, game_slot("saves"))];
    let deck_entry = [resolved("saves", &deck.join("saves"), SaveEntryKind::Directory, game_slot("saves"))];
    let (mut pc_state, mut deck_state) = (State::new(), State::new());

    write(&pc.join("saves/s"), "base");
    run(&cloud, &pc_entry, &mut pc_state, SyncPhase::AfterEnd).await;
    run(&cloud, &deck_entry, &mut deck_state, SyncPhase::BeforeStart).await;
    // The PC starts, up to date, meanwhile the Deck uploads, then the PC ends with its own progress
    run(&cloud, &pc_entry, &mut pc_state, SyncPhase::BeforeStart).await;
    write(&deck.join("saves/s"), "deck");
    run(&cloud, &deck_entry, &mut deck_state, SyncPhase::AfterEnd).await;
    write(&pc.join("saves/s"), "pc");
    let uploads = *cloud.uploads.borrow();
    let status = run(&cloud, &pc_entry, &mut pc_state, SyncPhase::AfterEnd).await;
    assert!(is_conflict(&status[0], true), "{:?}", status);
    assert_eq!(*cloud.uploads.borrow(), uploads);
}

/// Global entry has one local copy per game
#[tokio::test]
async fn global_entry_has_one_local_copy_per_game() {
    // One emulator config for all games: the prefix of game A and of game B each hold a copy
    let root = TempDir::new("global");
    let cloud = FakeCloud::default();
    let slot = SaveSlot {
        binding: SaveBinding::Global,
        share_key: Some("emulator".into()),
        entry_name: "config".into(),
        device_id: Some("pc".into()),
    };
    let game_a = [resolved("config", &root.join("game_a/Config.json"), SaveEntryKind::File, slot.clone())];
    let game_b = [resolved("config", &root.join("game_b/Config.json"), SaveEntryKind::File, slot.clone())];
    // Separate states: they are stored per game
    let (mut a_state, mut game_b_state) = (State::new(), State::new());

    write(&root.join("game_a/Config.json"), "{\"pad\":\"pad_a\"}");
    assert_eq!(run(&cloud, &game_a, &mut a_state, SyncPhase::AfterEnd).await, vec![EntrySyncStatus::Uploaded]);
    // Game B gets the controller set up in game A
    assert_eq!(run(&cloud, &game_b, &mut game_b_state, SyncPhase::BeforeStart).await, vec![EntrySyncStatus::Downloaded]);
    assert_eq!(read(&root.join("game_b/Config.json")), "{\"pad\":\"pad_a\"}");
    // A change in game B reaches game A, its copy is unchanged since its last sync
    write(&root.join("game_b/Config.json"), "{\"pad\":\"pad_b\"}");
    run(&cloud, &game_b, &mut game_b_state, SyncPhase::AfterEnd).await;
    assert_eq!(run(&cloud, &game_a, &mut a_state, SyncPhase::BeforeStart).await, vec![EntrySyncStatus::Downloaded]);
    assert_eq!(read(&root.join("game_a/Config.json")), "{\"pad\":\"pad_b\"}");

    // Per device: the Deck's copy is a different archive and starts empty
    let deck_slot = SaveSlot { device_id: Some("deck".into()), ..slot };
    let deck = [resolved("config", &root.join("deck/Config.json"), SaveEntryKind::File, deck_slot)];
    let mut deck_state = State::new();
    assert_eq!(run(&cloud, &deck, &mut deck_state, SyncPhase::BeforeStart).await, vec![EntrySyncStatus::UpToDate]);
    assert!(!root.join("deck/Config.json").exists());
}

/// Entries are independent
#[tokio::test]
async fn entries_are_independent() {
    let pc = TempDir::new("pc");
    let cloud = FakeCloud::default();
    let entries = [
        resolved("saves", &pc.join("saves"), SaveEntryKind::Directory, game_slot("saves")),
        resolved("config", &pc.join("config.ini"), SaveEntryKind::File, game_slot("config")),
    ];
    let mut state = State::new();
    write(&pc.join("saves/s"), "s");
    write(&pc.join("config.ini"), "c");
    assert_eq!(run(&cloud, &entries, &mut state, SyncPhase::AfterEnd).await, vec![EntrySyncStatus::Uploaded, EntrySyncStatus::Uploaded]);
    // Only the config changes: only it is uploaded
    write(&pc.join("config.ini"), "c2");
    assert_eq!(run(&cloud, &entries, &mut state, SyncPhase::AfterEnd).await, vec![EntrySyncStatus::UpToDate, EntrySyncStatus::Uploaded]);
    assert_eq!(*cloud.uploads.borrow(), 3);
    assert!(cloud.newest(&game_slot("config").key()).is_some());
}

/// Invalid entries and offline
#[tokio::test]
async fn invalid_entries_and_offline() {
    let pc = TempDir::new("pc");
    let mut invalid = resolved("broken", &pc.join("x"), SaveEntryKind::Directory, game_slot("broken"));
    invalid.error = Some(SaveEntryError::UnknownPlaceholder { placeholder: "{USER_HOME}".into() });
    invalid.path = None;
    let ok = resolved("saves", &pc.join("saves"), SaveEntryKind::Directory, game_slot("saves"));
    let entries = [invalid.clone(), ok];
    let mut state = State::new();

    let offline = FakeCloud { fail_list: true, ..Default::default() };
    let status = run(&offline, &entries, &mut state, SyncPhase::BeforeStart).await;
    assert!(matches!(&status[0], EntrySyncStatus::Invalid { .. }));
    assert!(matches!(&status[1], EntrySyncStatus::Error { message } if message.contains("offline")));
    assert!(state.is_empty(), "nothing recorded while offline");

    // Only invalid entries: the cloud is not even asked
    let status = run(&offline, &[invalid], &mut state, SyncPhase::BeforeStart).await;
    assert!(matches!(&status[0], EntrySyncStatus::Invalid { error: SaveEntryError::UnknownPlaceholder { .. } }));
}

/// Kind mismatch is refused
#[tokio::test]
async fn kind_mismatch_is_refused() {
    let pc = TempDir::new("pc");
    let cloud = FakeCloud::default();
    let slot = game_slot("config");
    let as_file = [resolved("config", &pc.join("a/config"), SaveEntryKind::File, slot.clone())];
    let as_dir = [resolved("config", &pc.join("b/config"), SaveEntryKind::Directory, slot)];
    let (mut a, mut b) = (State::new(), State::new());
    write(&pc.join("a/config"), "file");
    run(&cloud, &as_file, &mut a, SyncPhase::AfterEnd).await;
    let status = run(&cloud, &as_dir, &mut b, SyncPhase::BeforeStart).await;
    assert!(matches!(&status[0], EntrySyncStatus::Error { message } if message.starts_with("KIND_MISMATCH")), "{:?}", status);
    assert!(!pc.join("b/config").exists());
}

/// Remote version JSON
#[test]
fn remote_version_json() {
    let json = r#"[{"saveGameUUID":"v1","binding":"GLOBAL","owningGameUUID":null,"shareKey":"emulator",
        "entryName":"config","slotDeviceId":"pc","kind":"FILE","modified":"2026-11-16T10:00:00",
        "checksum":"abc","checksumType":"MD5","deviceId":"pc","deviceName":"PC"}]"#;
    let versions: Vec<RemoteVersion> = serde_json::from_str(json).unwrap();
    let slot = SaveSlot {
        binding: SaveBinding::Global,
        share_key: Some("emulator".into()),
        entry_name: "config".into(),
        device_id: Some("pc".into()),
    };
    assert!(versions[0].belongs_to(&slot));
    assert!(!versions[0].belongs_to(&SaveSlot { device_id: None, ..slot }));
}

/// Report JSON for the UI
#[test]
fn report_json_for_the_ui() {
    let pc = TempDir::new("json");
    let report = SyncReport {
        entries: vec![EntrySyncResult {
            entry: resolved("saves", &pc.join("saves"), SaveEntryKind::Directory, game_slot("saves")),
            status: EntrySyncStatus::Conflict {
                local_hash: "a".into(),
                remote_hash: "b".into(),
                remote_modified: "t".into(),
                remote_device_name: Some("Deck".into()),
                pending: false,
            },
        }],
    };
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["entries"][0]["entry"]["name"], "saves");
    assert_eq!(json["entries"][0]["entry"]["binding"], "GAME");
    assert_eq!(json["entries"][0]["status"]["status"], "conflict");
    assert_eq!(json["entries"][0]["status"]["remoteDeviceName"], "Deck");
    assert_eq!(report.open_conflicts().len(), 1);
}

/// Manual: two devices synchronise through a real backend (`FREAM_E2E_SERVER`, `FREAM_E2E_JWT`,
/// `FREAM_E2E_OWNING_GAME`: an owning game of the token's user without archives yet)
/// `cargo test --lib e2e_two_devices_against_a_backend -- --ignored --nocapture`
#[tokio::test]
#[ignore]
async fn e2e_two_devices_against_a_backend() {
    let server = std::env::var("FREAM_E2E_SERVER").expect("FREAM_E2E_SERVER");
    let jwt = std::env::var("FREAM_E2E_JWT").expect("FREAM_E2E_JWT");
    let owning = std::env::var("FREAM_E2E_OWNING_GAME").expect("FREAM_E2E_OWNING_GAME");
    let device = |id: &str| {
        let mut cloud = HttpCloud::new(&server, &jwt, &owning);
        cloud.device_id = id.to_string();
        cloud.device_name = format!("E2E {}", id);
        cloud
    };
    let (pc_cloud, deck_cloud) = (device("e2e-pc"), device("e2e-deck"));
    let pc = TempDir::new("e2e-pc");
    let deck = TempDir::new("e2e-deck");
    let group = SaveSlot { binding: SaveBinding::Group, share_key: Some("emulator".into()), entry_name: "saves".into(), device_id: None };
    let config = |dev: &str| SaveSlot {
        binding: SaveBinding::Global,
        share_key: Some("emulator".into()),
        entry_name: "config".into(),
        device_id: Some(dev.into()),
    };
    let entries = |root: &TempDir, dev: &str| {
        vec![
            resolved("game", &root.join("game"), SaveEntryKind::Directory, game_slot("game")),
            resolved("saves", &root.join("bis/user"), SaveEntryKind::Directory, group.clone()),
            resolved("config", &root.join("Config.json"), SaveEntryKind::File, config(dev)),
        ]
    };
    let (pc_entries, deck_entries) = (entries(&pc, "e2e-pc"), entries(&deck, "e2e-deck"));
    let (mut pc_state, mut deck_state) = (State::new(), State::new());
    let none: HashMap<String, SaveResolution> = HashMap::new();
    let statuses = |r: SyncReport| r.entries.into_iter().map(|e| e.status).collect::<Vec<_>>();
    use EntrySyncStatus::*;

    // Start from an empty cloud, archives of earlier runs
    for version in pc_cloud.list().await.unwrap() {
        let res = pc_cloud
            .auth(pc_cloud.client.post(format!("{}/api/user/save-game/delete?saveGameUUID={}", pc_cloud.base_url, version.id)))
            .send()
            .await
            .unwrap();
        assert!(res.status().is_success());
    }

    // PC plays: everything is uploaded
    write(&pc.join("game/slot1.sav"), "pc 1");
    write(&pc.join("bis/user/save/0000000000000001/0/data"), "emulator pc 1");
    write(&pc.join("Config.json"), "{\"pad\":\"pad_a\"}");
    let r = statuses(sync_entries(&pc_cloud, &pc_entries, &mut pc_state, SyncPhase::AfterEnd, &none).await);
    assert_eq!(r, vec![Uploaded, Uploaded, Uploaded], "{:?}", r);

    // Deck: shared entries come down, its own config archive does not exist yet
    let r = statuses(sync_entries(&deck_cloud, &deck_entries, &mut deck_state, SyncPhase::BeforeStart, &none).await);
    assert_eq!(r, vec![Downloaded, Downloaded, UpToDate], "{:?}", r);
    assert_eq!(read(&deck.join("game/slot1.sav")), "pc 1");
    assert_eq!(read(&deck.join("bis/user/save/0000000000000001/0/data")), "emulator pc 1");
    assert!(!deck.join("Config.json").exists(), "per device: the PC's controller config stays on the PC");

    // Deck plays and sets up its own controller
    write(&deck.join("game/slot1.sav"), "deck 2");
    write(&deck.join("Config.json"), "{\"pad\":\"deck\"}");
    let r = statuses(sync_entries(&deck_cloud, &deck_entries, &mut deck_state, SyncPhase::AfterEnd, &none).await);
    assert_eq!(r, vec![Uploaded, UpToDate, Uploaded], "{:?}", r);

    // PC gets the Deck's game save, keeps its own config
    let r = statuses(sync_entries(&pc_cloud, &pc_entries, &mut pc_state, SyncPhase::BeforeStart, &none).await);
    assert_eq!(r, vec![Downloaded, UpToDate, UpToDate], "{:?}", r);
    assert_eq!(read(&pc.join("game/slot1.sav")), "deck 2");
    assert_eq!(read(&pc.join("Config.json")), "{\"pad\":\"pad_a\"}");

    // Both change the game save: conflict before the start, decided "keep local" on the PC
    write(&pc.join("game/slot1.sav"), "pc 3");
    write(&deck.join("game/slot1.sav"), "deck 3");
    sync_entries(&deck_cloud, &deck_entries, &mut deck_state, SyncPhase::AfterEnd, &none).await;
    let r = statuses(sync_entries(&pc_cloud, &pc_entries, &mut pc_state, SyncPhase::BeforeStart, &none).await);
    assert!(matches!(&r[0], Conflict { pending: false, remote_device_name: Some(n), .. } if n == "E2E e2e-deck"), "{:?}", r);
    let local = HashMap::from([("game".to_string(), SaveResolution::Local)]);
    let r = statuses(sync_entries(&pc_cloud, &pc_entries, &mut pc_state, SyncPhase::Manual, &local).await);
    assert_eq!(r[0], Uploaded);

    // Restore the Deck's "deck 2" version: it becomes the newest and reaches both devices
    let versions = pc_cloud.list().await.unwrap();
    let game_versions: Vec<&RemoteVersion> = versions.iter().filter(|v| v.belongs_to(&game_slot("game"))).collect();
    assert_eq!(game_versions.len(), 3, "retention 3 per archive: {:?}", game_versions.iter().map(|v| &v.modified).collect::<Vec<_>>());
    let mut sorted = game_versions.clone();
    sorted.sort_by(|a, b| b.modified.cmp(&a.modified));
    let deck2 = sorted[2];
    assert_eq!(deck2.device_name.as_deref(), Some("E2E e2e-deck"));
    pc_cloud.restore(&deck2.id).await.unwrap();
    let r = statuses(sync_entries(&pc_cloud, &pc_entries, &mut pc_state, SyncPhase::BeforeStart, &none).await);
    assert_eq!(r[0], Downloaded, "{:?}", r);
    assert!(read(&pc.join("game/slot1.sav")).starts_with("deck"), "restored version is a Deck version");

    // The archive holds a file: a folder entry of the same name is refused
    let wrong = [resolved("config", &pc.join("as-dir"), SaveEntryKind::Directory, config("e2e-pc"))];
    write(&pc.join("as-dir/x"), "x");
    let r = statuses(sync_entries(&pc_cloud, &wrong, &mut State::new(), SyncPhase::BeforeStart, &none).await);
    assert!(matches!(&r[0], Error { message } if message.starts_with("KIND_MISMATCH")), "{:?}", r);
    let r = pc_cloud
        .upload(&Upload { slot: config("e2e-pc"), kind: SaveEntryKind::Directory, checksum: "x".into() }, pack(&pc.join("as-dir"), SaveEntryKind::Directory).unwrap())
        .await;
    assert!(matches!(&r, Err(m) if m.contains("409")), "server refuses the other kind: {:?}", r);
    println!("e2e ok: {} versions in the cloud", pc_cloud.list().await.unwrap().len());
}
