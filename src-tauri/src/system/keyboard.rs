//! The host's keyboard layout, for programs Fream starts inside gamescope
//!
//! gamescope builds its keymap from `XKB_DEFAULT_LAYOUT` / `XKB_DEFAULT_VARIANT` / `XKB_DEFAULT_OPTIONS`,
//! libxkbcommon and otherwise uses `us`: on a German desktop the game and the overlay got QWERTY (z/y swapped,
//! symbols on the wrong keys, measured: typed `xyz-()` arrived as `xzy/*(`). The desktop's layout is read from:
//! - Wayland: the keymap the compositor sends every client, `wl_keyboard.keymap`, already compiled. Its symbols
//!   section is named after the layouts, e.g. `pc_de_inet(evdev)` or `pc+us+de(nodeadkeys):2+inet(evdev)`.
//!   Works for every libxkbcommon compositor, GNOME, KDE, wlroots
//! - X11: the root window property `_XKB_RULES_NAMES`, rules, model, layout, variant, options. Not used on Wayland:
//!   the desktop's Xwayland always reports `us` there, whatever the real layout is

use std::io::Read;

use wayland_client::protocol::{wl_keyboard, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle};

/// Layouts and variants as libxkbcommon's `XKB_DEFAULT_*` variables take them, comma separated, one per group
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyboardLayout {
    pub layout: String,
    pub variant: String,
    /// Only known on X11, the compiled Wayland keymap does not name its options reliably
    pub options: Option<String>,
}

impl KeyboardLayout {
    /// Environment for gamescope, empty if the user set `XKB_DEFAULT_LAYOUT` himself, his choice wins
    ///
    /// # Returns
    /// Vec<(&str, String)>
    pub fn gamescope_env(&self) -> Vec<(&'static str, String)> {
        if std::env::var_os("XKB_DEFAULT_LAYOUT").is_some() {
            return Vec::new();
        }
        let mut env = vec![("XKB_DEFAULT_LAYOUT", self.layout.clone()), ("XKB_DEFAULT_VARIANT", self.variant.clone())];
        if let Some(options) = self.options.as_ref().filter(|o| !o.is_empty()) {
            env.push(("XKB_DEFAULT_OPTIONS", options.clone()));
        }
        env
    }
}

/// Helper Method: Splits `s` at any of `separators` that are not inside parentheses
///
/// # Arguments
/// * `s` - &str
/// * `separators` - &[char]
///
/// # Returns
/// Vec<&str>
fn split_outside_parens<'a>(s: &'a str, separators: &[char]) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0i32, 0usize);
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            c if depth == 0 && separators.contains(&c) => {
                parts.push(&s[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// Helper Method: Word looks like a layout name
///
/// # Arguments
/// * `token` - word
///
/// # Returns
/// true for layout names
fn is_layout_token(token: &str) -> bool {
    let name = token.split('(').next().unwrap_or("");
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Layouts of a symbols section name (`pc+de(nodeadkeys)+us:2+inet(evdev)+ctrl(nocaps)`, `+` may be written as
/// `_`): the first part after `pc` is group 1, parts with `:N` are group N, everything else (`inet()`, options)
/// is no layout. `None` if no layout can be recognised
///
/// # Arguments
/// * `name` - &str
///
/// # Returns
/// Option<KeyboardLayout>
pub fn parse_symbols_name(name: &str) -> Option<KeyboardLayout> {
    let mut parts = split_outside_parens(name.trim(), &['+', '_']).into_iter().filter(|p| !p.is_empty());
    let mut first = parts.next()?;
    if first == "pc" {
        first = parts.next()?;
    }
    let mut groups: Vec<(usize, &str)> = Vec::new();
    if !first.contains(':') && is_layout_token(first) {
        groups.push((1, first));
    }
    for part in parts {
        if let Some((token, group)) = part.rsplit_once(':') {
            if let Ok(group) = group.parse::<usize>() {
                if (2..=4).contains(&group) && is_layout_token(token) {
                    groups.push((group, token));
                }
            }
        }
    }
    if groups.first().map(|g| g.0) != Some(1) {
        return None;
    }
    groups.sort_by_key(|g| g.0);
    let (mut layouts, mut variants) = (Vec::new(), Vec::new());
    for (_, token) in groups {
        match token.split_once('(') {
            Some((layout, variant)) => {
                layouts.push(layout.to_string());
                variants.push(variant.trim_end_matches(')').to_string());
            }
            None => {
                layouts.push(token.to_string());
                variants.push(String::new());
            }
        }
    }
    Some(KeyboardLayout { layout: layouts.join(","), variant: variants.join(","), options: None })
}

/// The symbols section name of a keymap in xkb text format, `xkb_symbols "<name>" {`
///
/// # Arguments
/// * `keymap` - &str
///
/// # Returns
/// Option<&str>
pub fn keymap_symbols_name(keymap: &str) -> Option<&str> {
    let rest = &keymap[keymap.find("xkb_symbols")? + "xkb_symbols".len()..];
    let start = rest.find('"')? + 1;
    let end = start + rest[start..].find('"')?;
    Some(&rest[start..end])
}

/// `_XKB_RULES_NAMES`, NUL separated: rules, model, layout, variant, options
///
/// # Arguments
/// * `value` - &[u8]
///
/// # Returns
/// Option<KeyboardLayout>
pub fn parse_rules_names(value: &[u8]) -> Option<KeyboardLayout> {
    let fields: Vec<String> = value.split(|b| *b == 0).map(|f| String::from_utf8_lossy(f).into_owned()).collect();
    let layout = fields.get(2).filter(|l| !l.is_empty())?.clone();
    Some(KeyboardLayout {
        layout,
        variant: fields.get(3).cloned().unwrap_or_default(),
        options: fields.get(4).cloned().filter(|o| !o.is_empty()),
    })
}

/// The desktop's layout, `None` if it cannot be determined, gamescope then keeps its default
///
/// # Returns
/// Option<KeyboardLayout>
pub fn host_keyboard_layout() -> Option<KeyboardLayout> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return wayland_keymap().as_deref().and_then(keymap_symbols_name).and_then(parse_symbols_name);
    }
    if std::env::var_os("DISPLAY").is_some() {
        return x11_rules_names();
    }
    None
}

/// Helper Method: Layout from the X11 rules property
///
/// # Returns
/// KeyboardLayout, None without X11
fn x11_rules_names() -> Option<KeyboardLayout> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let atom = conn.intern_atom(true, b"_XKB_RULES_NAMES").ok()?.reply().ok()?.atom;
    let reply = conn.get_property(false, root, atom, AtomEnum::ANY, 0, 1024).ok()?.reply().ok()?;
    parse_rules_names(&reply.value)
}


/// Wayland client reading the keymap
#[derive(Default)]
struct KeymapReader {
    seat: Option<wl_seat::WlSeat>,
    keymap: Option<String>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for KeymapReader {
    /// Binds seat and keyboard from the registry
    ///
    /// # Arguments
    /// * `state` - reader
    /// * `registry` - registry
    /// * `event` - registry event
    /// * `qh` - queue
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, version } = event {
            if interface == "wl_seat" && state.seat.is_none() {
                state.seat = Some(registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(5), qh, ()));
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for KeymapReader {
    /// Seat events, not needed
    fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for KeymapReader {
    /// Reads the keymap the compositor sends
    ///
    /// # Arguments
    /// * `state` - reader
    /// * `event` - keyboard event
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap { fd, size, .. } = event {
            // At most a few hundred KB, GNOME: 37 KB, never read more than announced
            let mut buf = Vec::with_capacity(size.min(4 << 20) as usize);
            let _ = std::fs::File::from(fd).take(size.min(4 << 20) as u64).read_to_end(&mut buf);
            let text = String::from_utf8_lossy(&buf).trim_end_matches('\0').to_string();
            state.keymap = Some(text);
        }
    }
}

/// The compositor's current keymap as text, own short-lived connection
///
/// # Returns
/// Option<String>
pub fn wayland_keymap() -> Option<String> {
    let conn = Connection::connect_to_env().ok()?;
    let mut queue = conn.new_event_queue::<KeymapReader>();
    let qh = queue.handle();
    let _registry = conn.display().get_registry(&qh, ());
    let mut reader = KeymapReader::default();
    queue.roundtrip(&mut reader).ok()?;
    let keyboard = reader.seat.as_ref()?.get_keyboard(&qh, ());
    queue.roundtrip(&mut reader).ok()?;
    keyboard.release();
    reader.keymap
}

#[cfg(test)]
#[path = "../../tests/system/keyboard_test.rs"]
mod tests;
