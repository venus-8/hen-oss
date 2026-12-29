// Native keyboard-layout lookup and the snapshot shared by GUI and headless callers.
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, RwLock};

use color_eyre::eyre::{Result, eyre};

pub(super) type InputSourceRef = *const c_void;
pub(super) const KEY_ACTION_DISPLAY: u16 = 3;
/// The no-dead-keys option clear: a dead key starts a dead-key state and
/// reports no character, which is what the layout snapshot wants for the
/// character a key types.
pub(super) const NO_DEAD_KEYS: isize = 0;
/// `kUCKeyTranslateNoDeadKeysMask` (bit 0): a dead key reports its base
/// character (`^`, `´`, `` ` ``) instead of starting a dead-key state.
pub(super) const KEY_TRANSLATE_NO_DEAD_KEYS: isize = 1;
pub(super) const NO_MODIFIER_STATE: u32 = 0;
/// Carbon `cmdKey >> 8`, the UCKeyTranslate modifier state for the Command layer.
pub(super) const COMMAND_MODIFIER_STATE: u32 = 1;
/// Carbon `shiftKey >> 8`, the UCKeyTranslate modifier state for the Shift layer.
pub(super) const SHIFT_MODIFIER_STATE: u32 = 2;
pub(super) static KEY_CODES: LayoutSnapshot = LayoutSnapshot::new();
pub(super) static LAYOUT_ACCESS: Mutex<()> = Mutex::new(());
#[cfg(test)]
pub(crate) static INPUT_SOURCE_QUERIES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCopyCurrentKeyboardLayoutInputSource() -> InputSourceRef;
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> InputSourceRef;
    static kTISPropertyUnicodeKeyLayoutData: *const c_void;
    fn TISGetInputSourceProperty(
        input_source: InputSourceRef,
        property_key: *const c_void,
    ) -> *const c_void;
    fn UCKeyTranslate(
        layout: *const u8,
        key_code: u16,
        key_action: u16,
        modifier_state: u32,
        keyboard_type: u32,
        options: isize,
        dead_key_state: *mut u32,
        max_length: isize,
        actual_length: *mut isize,
        output: *mut u16,
    ) -> i32;
    fn LMGetKbdType() -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
    fn CFRelease(value: *const c_void);
}

/// Character key codes for the active layout's plain, Shift, and Command
/// layers. Layouts such as "Dvorak – QWERTY ⌘" switch to a different
/// arrangement while Command is held, so Command shortcuts must resolve
/// against that layer; typing a character has to know whether the layout
/// types it with Shift.
#[derive(Debug, PartialEq)]
pub(super) struct LayoutCodes {
    pub(super) plain: HashMap<char, u16>,
    pub(super) shift: HashMap<char, u16>,
    pub(super) command: HashMap<char, u16>,
}

impl LayoutCodes {
    pub(super) fn key_code(&self, character: char, command: bool) -> Option<u16> {
        let character = character.to_ascii_lowercase();
        command
            .then(|| self.command.get(&character))
            .flatten()
            .or_else(|| self.plain.get(&character))
            .copied()
    }

    /// The key that types `character` with no Command held, and whether it
    /// needs Shift. Case matters here: `A` needs Shift where `a` does not.
    pub(super) fn typing_key(&self, character: char) -> Option<(u16, bool)> {
        match self.plain.get(&character) {
            Some(&key_code) => Some((key_code, false)),
            None => self.shift.get(&character).map(|&key_code| (key_code, true)),
        }
    }
}

/// The published layout codes. The main thread replaces them whole when the
/// selected input source changes; any thread reads the current ones without
/// touching TIS, and sees either the old codes or the new, never a mix.
pub(super) struct LayoutSnapshot(RwLock<Option<Arc<LayoutCodes>>>);

impl LayoutSnapshot {
    pub(super) const fn new() -> Self {
        Self(RwLock::new(None))
    }

    pub(super) fn get(&self) -> Option<Arc<LayoutCodes>> {
        self.0
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Publishes `codes`; returns whether they differ from the current ones.
    pub(super) fn publish(&self, codes: LayoutCodes) -> bool {
        let mut current = self.0.write().unwrap_or_else(|error| error.into_inner());
        if current.as_deref() == Some(&codes) {
            return false;
        }
        *current = Some(Arc::new(codes));
        true
    }
}

/// The key that produces `character` on the active layout's plain layer.
pub fn key_code_for(character: char) -> Result<u16> {
    resolve_key_code(character, false)
}

/// The key that produces `character` in a shortcut, on the Command layer
/// when the shortcut holds Command.
#[cfg_attr(test, allow(dead_code))]
pub fn shortcut_key_code(character: char, command: bool) -> Result<u16> {
    resolve_key_code(character, command)
}

pub(super) fn resolve_key_code(character: char, command: bool) -> Result<u16> {
    let cached = || {
        KEY_CODES.get().map(|codes| {
            codes
                .key_code(character, command)
                .ok_or_else(|| eyre!("current keyboard layout has no key for {character:?}"))
        })
    };
    if let Some(result) = cached() {
        return result;
    }
    // Headless callers retain live-layout resolution. GUI callers publish the
    // snapshot on the main thread; even a cache miss then returns without
    // entering TIS.
    let _access = LAYOUT_ACCESS
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(result) = cached() {
        return result;
    }
    let source = LayoutSource::current()?;
    let layout = source.layout_bytes()?;
    let mut target = [0; 4];
    let target = character.encode_utf8(&mut target);
    let find = |modifier_state| {
        (0..128).find(|&key_code| {
            translate(layout, key_code, modifier_state)
                .is_some_and(|translated| translated.eq_ignore_ascii_case(target))
        })
    };
    let result = command
        .then(|| find(COMMAND_MODIFIER_STATE))
        .flatten()
        .or_else(|| find(NO_MODIFIER_STATE));
    drop(source);
    // Non-Latin layouts produce no ASCII letters with an empty modifier state;
    // resolve those against the ASCII-capable layout like AppKit does.
    result
        .or_else(|| ascii_capable_key_code(character))
        .ok_or_else(|| eyre!("current keyboard layout has no key for {character:?}"))
}

/// The base character `code` types on the active layout, translated with the
/// no-dead-keys option so a dead key names itself. The shortcut recorder
/// falls back to it when AppKit gives no character for a key: on a German
/// layout the key left of 1 (ISO section, virtual key code 10) is `^`.
///
/// Enters TIS, so only the main thread or a headless CLI process may call it.
pub fn key_label(code: u16) -> Option<String> {
    with_layout(|layout| {
        translate_with_options(layout, code, NO_MODIFIER_STATE, KEY_TRANSLATE_NO_DEAD_KEYS)
    })
    .flatten()
}

/// The key whose base character is `character` on the active layout,
/// translated with the no-dead-keys option: `^` names the ISO section key on
/// a German layout, where AppKit reports no character for the dead key.
///
/// Enters TIS, so only the main thread or a headless CLI process may call it.
pub fn key_code_for_base_label(character: char) -> Option<u16> {
    let mut target = [0; 4];
    let target = character.encode_utf8(&mut target);
    with_layout(|layout| {
        (0..128).find(|&key_code| {
            translate_with_options(
                layout,
                key_code,
                NO_MODIFIER_STATE,
                KEY_TRANSLATE_NO_DEAD_KEYS,
            )
            .is_some_and(|translated| translated.eq_ignore_ascii_case(target))
        })
    })
    .flatten()
}

/// Runs `read` against the active layout's bytes under the layout lock, as
/// every other native layout lookup does.
///
/// Enters TIS, so only the main thread or a headless CLI process may call it.
pub(super) fn with_layout<T>(read: impl FnOnce(*const u8) -> T) -> Option<T> {
    let _access = LAYOUT_ACCESS
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let source = LayoutSource::current().ok()?;
    let layout = source.layout_bytes().ok()?;
    Some(read(layout))
}

/// The character `code` types with Command held on the active layout, read
/// from the published snapshot only (never TIS): a capture's key log names
/// keys with it.
#[cfg(hex_capture)]
pub fn command_character(code: u16) -> Option<char> {
    let codes = KEY_CODES.get()?;
    codes
        .command
        .iter()
        .chain(&codes.plain)
        .find(|(_, key_code)| **key_code == code)
        .map(|(character, _)| *character)
}

/// Whether `code` is the key for `character` on the active layout's Command
/// layer, read from the published snapshot only (never TIS).
#[cfg(hex_capture)]
pub fn is_command_char(code: u16, character: char) -> Option<bool> {
    Some(KEY_CODES.get()?.key_code(character, true) == Some(code))
}

/// GUI startup must build this snapshot on the main thread before starting
/// workers; [`refresh_layout`] rebuilds it there when the selected input
/// source changes. Lookups, including misses, never re-enter TIS/TSM from a
/// worker thread.
pub fn initialize_layout() -> Result<()> {
    if KEY_CODES.get().is_some() {
        return Ok(());
    }
    let _access = LAYOUT_ACCESS
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if KEY_CODES.get().is_none() {
        KEY_CODES.publish(read_layout()?);
    }
    Ok(())
}

/// Rebuilds the snapshot from the now-selected input source, on the main
/// thread, and publishes it whole. Returns whether any key moved.
pub fn refresh_layout(_mtm: objc2::MainThreadMarker) -> Result<bool> {
    let _access = LAYOUT_ACCESS
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    Ok(KEY_CODES.publish(read_layout()?))
}

pub(super) fn read_layout() -> Result<LayoutCodes> {
    let source = LayoutSource::current()?;
    let mut codes = collect_layout_codes(&source, NO_MODIFIER_STATE)?;
    let shift = collect_shifted_key_codes(&source).unwrap_or_default();
    let command = collect_layout_codes(&source, COMMAND_MODIFIER_STATE).unwrap_or_default();
    drop(source);
    // Non-Latin layouts (Russian, Hebrew, …) produce no ASCII letters with an
    // empty modifier state, so shortcuts like Cmd+V would miss. Appkit resolves
    // those against the ASCII-capable layout; mirror that here by filling the
    // missing letters from the ASCII-capable input source.
    if ('a'..='z').any(|character| !codes.contains_key(&character))
        && let Some(ascii_codes) = ascii_capable_key_codes()
    {
        fill_missing_ascii_letters(&mut codes, ascii_codes);
    }
    Ok(LayoutCodes {
        plain: codes,
        shift,
        command,
    })
}

pub(super) fn ascii_capable_key_codes() -> Option<HashMap<char, u16>> {
    // Called only while LAYOUT_ACCESS is held: on the main thread for the GUI
    // snapshot, or by a headless caller without one.
    collect_layout_codes(&LayoutSource::ascii_capable()?, NO_MODIFIER_STATE).ok()
}

pub(super) fn fill_missing_ascii_letters(
    codes: &mut HashMap<char, u16>,
    fallback: HashMap<char, u16>,
) {
    for (character, key_code) in fallback {
        if character.is_ascii_alphabetic() {
            codes.entry(character).or_insert(key_code);
        }
    }
}

/// Resolves a character against the ASCII-capable layout for non-Latin
/// active layouts, mirroring how AppKit resolves shortcuts such as Cmd+V.
pub(super) fn ascii_capable_key_code(character: char) -> Option<u16> {
    if !character.is_ascii_alphabetic() {
        return None;
    }
    ascii_capable_key_codes()?
        .get(&character.to_ascii_lowercase())
        .copied()
}

pub(super) fn collect_layout_codes(
    source: &LayoutSource,
    modifier_state: u32,
) -> Result<HashMap<char, u16>> {
    let layout = source.layout_bytes()?;
    Ok(collect_key_codes((0..128).filter_map(|key_code| {
        let translated = translate(layout, key_code, modifier_state)?;
        let character = translated.chars().next()?.to_ascii_lowercase();
        Some((character, key_code))
    })))
}

/// The characters keys type with Shift held, spelled as they type (`A`, `!`)
/// rather than folded to lowercase: typing an uppercase letter or a shifted
/// symbol looks the character up as it stands.
pub(super) fn collect_shifted_key_codes(source: &LayoutSource) -> Result<HashMap<char, u16>> {
    let layout = source.layout_bytes()?;
    Ok(collect_key_codes((0..128).filter_map(|key_code| {
        let translated = translate(layout, key_code, SHIFT_MODIFIER_STATE)?;
        Some((translated.chars().next()?, key_code))
    })))
}

pub(super) fn collect_key_codes(
    entries: impl IntoIterator<Item = (char, u16)>,
) -> HashMap<char, u16> {
    entries
        .into_iter()
        .fold(HashMap::new(), |mut codes, (character, key_code)| {
            codes.entry(character).or_insert(key_code);
            codes
        })
}

/// The key that types `character` on the active layout, and whether it needs
/// Shift. Read from the published snapshot only, so a worker thread never
/// enters TIS; a process without one (a headless CLI) types every character
/// from its Unicode string alone, as [`type_text`] does.
pub(super) fn typing_key(character: char) -> Option<(u16, bool)> {
    KEY_CODES.get()?.typing_key(character)
}

/// A retained TIS keyboard-layout input source, released on drop.
pub(super) struct LayoutSource(InputSourceRef);

impl LayoutSource {
    /// The active layout, falling back to the ASCII-capable layout.
    fn current() -> Result<Self> {
        #[cfg(test)]
        INPUT_SOURCE_QUERIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // SAFETY: TIS copy functions return retained immutable input-source objects.
        let source = unsafe { TISCopyCurrentKeyboardLayoutInputSource() };
        if !source.is_null() {
            return Ok(Self(source));
        }
        Self::ascii_capable().ok_or_else(|| eyre!("no keyboard layout input source is available"))
    }

    fn ascii_capable() -> Option<Self> {
        // SAFETY: TIS copy functions return retained immutable input-source objects.
        let source = unsafe { TISCopyCurrentASCIICapableKeyboardLayoutInputSource() };
        (!source.is_null()).then_some(Self(source))
    }

    /// The UCKeyboardLayout bytes, valid while this source is alive.
    fn layout_bytes(&self) -> Result<*const u8> {
        // SAFETY: The retained source remains alive for every property read.
        let layout_data =
            unsafe { TISGetInputSourceProperty(self.0, kTISPropertyUnicodeKeyLayoutData) };
        if layout_data.is_null() {
            return Err(eyre!("active keyboard layout has no Unicode mapping"));
        }
        // SAFETY: The property is CFData containing a UCKeyboardLayout for this source.
        Ok(unsafe { CFDataGetBytePtr(layout_data) })
    }
}

impl Drop for LayoutSource {
    fn drop(&mut self) {
        // SAFETY: TIS copy functions return a retained source that we own.
        unsafe { CFRelease(self.0) };
    }
}

pub(super) fn translate(layout: *const u8, key_code: u16, modifier_state: u32) -> Option<String> {
    translate_with_options(layout, key_code, modifier_state, NO_DEAD_KEYS)
}

pub(super) fn translate_with_options(
    layout: *const u8,
    key_code: u16,
    modifier_state: u32,
    options: isize,
) -> Option<String> {
    let mut dead_key_state = 0;
    let mut output = [0_u16; 4];
    let mut length = 0;
    // SAFETY: `layout` points into retained TIS layout data and output buffers are valid.
    let status = unsafe {
        UCKeyTranslate(
            layout,
            key_code,
            KEY_ACTION_DISPLAY,
            modifier_state,
            LMGetKbdType().into(),
            options,
            &mut dead_key_state,
            output.len() as isize,
            &mut length,
            output.as_mut_ptr(),
        )
    };
    (status == 0 && length > 0)
        .then(|| String::from_utf16(&output[..length as usize]).ok())
        .flatten()
}
