//! `options.ini` as `scripts\launch.ps1` reads it: `key = value` lines, `;` or `#` starts a comment, a key left
//! out keeps launch.ps1's default. Read whole and written back whole, with only the value of a changed line
//! replaced: its comments, blank lines, spacing, line ends and byte-order mark stay as they were.

use std::path::{Path, PathBuf};

/// The keys launch.ps1 takes, with its defaults for a key left out.
pub const KEYS: [(&str, &str); 14] = [
    ("frame_rate", "60"),
    ("resolution", "default"),
    ("display_mode", "window"),
    ("monitor", "main"),
    ("priority", "normal"),
    ("ds_triggers", "auto"),
    ("ds_lightbar", "default"),
    ("stream_budget", "default"),
    ("warm_up", "used"),
    ("mfg_unlocker", "off"),
    ("cache_dir", "default"),
    ("data_dir", "default"),
    ("dlss_dir", "none"),
    ("fsr_dir", "none"),
];

/// What launch.ps1's default for `key` is.
pub fn default_of(key: &str) -> &'static str {
    KEYS.iter().find(|k| k.0 == key).map_or("", |k| k.1)
}

/// The file as the repository has it, with launch.ps1's defaults: written when there is no options.ini, and the
/// source of the help text for a key whose comment is missing from the file.
pub const TEMPLATE: &str = "\
; What series-x.cmd and series-s.cmd start the game with: read at each launch.

; Frames a second the game aims for: 30, 40, 60. The game's own is 30. It wins over the
; frame-rate cap of the menu in the game (F10).
frame_rate = 60

; The game's output size: default (F10's choice, else the largest size that fits your main screen),
; or a size, as 1920x1080.
; A size wider than 16:9 (2560x1080, 3440x1440) runs natively ultrawide.
resolution = default

; How the game's window starts: window (a window with a frame) or borderless (a borderless
; window over its whole monitor, fullscreen without exclusive mode). Alt+Enter in the game
; switches between the two at any time.
display_mode = window

; Which display the game's window opens on: main, or a display's number as Windows numbers
; them (Settings > System > Display: 2, 3). With default resolution the game takes that
; display's size; with display_mode = borderless it covers that display.
monitor = main

; The game's budget for streamed textures and geometry in MB: default, or a number lower than
; the game's own (6236 as a Series X, 3977 as a Series S), as 2000. For a card whose memory
; fills (the VRAM row of the panel, F9). The game drops texture detail to fit; too low and
; textures load and drop in turn. A number at or above the game's own changes nothing.
stream_budget = default

; Which compiled pipelines the start prepares: used (those earlier runs drew with, about 5,000:
; a quick start, others are made the first time they are drawn, which can stutter once) or all
; (every pipeline the game is known to make, about 100,000: a longer first start, no compiling in play).
warm_up = used

; MFG Unlocker (a third party's winmm.dll, github.com/dashdogy/MFG-Unlocker; not shipped):
; on loads it, from bin\\winmm.dll, bin\\mfg\\winmm.dll or mfg\\winmm.dll, for DLSS frame generation on
; RTX 20 and 30 cards (then chosen in F10). off: not loaded.
mfg_unlocker = off

; The priority Windows gives the game's process: normal, above or high. Higher can steady frame
; times when other programs are busy.
priority = normal

; A DualSense's adaptive triggers (weapons, the R2 notch when driving, trigger rumble): auto (on
; whenever a DualSense is connected), on or off.
ds_triggers = auto

; The light bar of a DualSense or DualShock 4: default (magenta on a DualSense, as the
; PlayStation version), red, amber, white, magenta, or off (left as the pad has it).
ds_lightbar = default

; Where the translated shaders and compiled pipelines are kept, and the game's saves and
; settings: default is larp's own folders (%LOCALAPPDATA%\\larp\\cache and \\data), so what larp
; already compiled is used. Or a folder, as D:\\larp\\cache. Neither may be inside this folder.
cache_dir = default
data_dir = default

; The folders of the DLSS and FSR libraries (nvngx_dlss.dll, amd_fidelityfx_loader_dx12.dll),
; or none. The upscaler, its mode and sharpening are then set in the game, in the F10 menu.
dlss_dir = none
fsr_dir = none
";

pub struct Ini {
    pub path: PathBuf,
    lines: Vec<String>,
    crlf: bool,
    bom: bool,
    /// The file is not there (yet): the template stands in for it.
    pub missing: bool,
}

/// Where a line's comment starts (launch.ps1: `[;#].*$`), or its end.
fn comment_at(line: &str) -> usize {
    line.find([';', '#']).unwrap_or(line.len())
}

/// A value line's key (lower case, as launch.ps1 takes it) and value (unquoted), or `None` for a blank or comment
/// line. A line with text but no `=` gives the key with no value.
fn parse(line: &str) -> Option<(String, Option<String>)> {
    let code = line[..comment_at(line)].trim();
    if code.is_empty() {
        return None;
    }
    match code.split_once('=') {
        Some((k, v)) => Some((k.trim().to_ascii_lowercase(), Some(v.trim().trim_matches('"').to_owned()))),
        None => Some((code.to_ascii_lowercase(), None)),
    }
}

fn split_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned()).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

impl Ini {
    pub fn load(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => {
                let bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
                let text = String::from_utf8_lossy(if bom { &bytes[3..] } else { &bytes }).into_owned();
                let crlf = text.contains("\r\n") || !text.contains('\n');
                Self { path: path.to_owned(), lines: split_lines(&text), crlf, bom, missing: false }
            }
            Err(_) => Self { path: path.to_owned(), lines: split_lines(TEMPLATE), crlf: true, bom: false, missing: true },
        }
    }

    /// The value launch.ps1 would take for `key` (its last line), or its default.
    pub fn get(&self, key: &str) -> String {
        self.lines
            .iter()
            .filter_map(|l| parse(l))
            .filter(|(k, _)| k == key)
            .filter_map(|(_, v)| v)
            .last()
            .unwrap_or_else(|| default_of(key).to_owned())
    }

    /// What launch.ps1 would refuse: lines that are not an option, and values outside its rules.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for line in &self.lines {
            if let Some((k, v)) = parse(line) {
                if v.is_none() || !KEYS.iter().any(|(key, _)| *key == k) {
                    out.push(format!("options.ini: not an option: {}", line.trim()));
                }
            }
        }
        for (key, _) in KEYS {
            if let Some(why) = check(key, &self.get(key)) {
                out.push(format!("options.ini: {why}"));
            }
        }
        out
    }

    /// Sets `key` to `value`: the last line of the key has its value replaced (its spacing, quotes and comment
    /// kept); a key with no line gets one at the end. Then writes the file.
    pub fn set(&mut self, key: &str, value: &str) -> std::io::Result<()> {
        let at = self.lines.iter().rposition(|l| parse(l).is_some_and(|(k, v)| k == key && v.is_some()));
        match at {
            Some(i) => {
                let line = &self.lines[i];
                let cut = comment_at(line);
                let (code, comment) = line.split_at(cut);
                let eq = code.find('=').unwrap_or(code.len());
                let after = &code[eq + 1..];
                let lead = &after[..after.len() - after.trim_start().len()];
                let trail = if comment.is_empty() { "" } else { &after[after.trim_end().len()..] };
                let quoted = after.trim().starts_with('"');
                let v = if quoted { format!("\"{value}\"") } else { value.to_owned() };
                let lead = if lead.is_empty() { " " } else { lead };
                self.lines[i] = format!("{}={lead}{v}{trail}{comment}", &code[..eq]);
            }
            None => self.lines.push(format!("{key} = {value}")),
        }
        self.save()
    }

    fn save(&mut self) -> std::io::Result<()> {
        let end = if self.crlf { "\r\n" } else { "\n" };
        let mut text = String::new();
        if self.bom {
            text.push('\u{FEFF}');
        }
        for l in &self.lines {
            text.push_str(l);
            text.push_str(end);
        }
        let tmp = self.path.with_extension("ini.tmp");
        std::fs::write(&tmp, text.as_bytes())?;
        std::fs::rename(&tmp, &self.path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        self.missing = false;
        Ok(())
    }

    /// The comment over `key`'s line in the file (the block of `;` lines above it, past the other keys of its
    /// group), as one paragraph; the template's when the file has none.
    pub fn help(&self, key: &str) -> String {
        help_in(&self.lines, key).unwrap_or_else(|| help_in(&split_lines(TEMPLATE), key).unwrap_or_default())
    }
}

fn help_in(lines: &[String], key: &str) -> Option<String> {
    let at = lines.iter().rposition(|l| parse(l).is_some_and(|(k, _)| k == key))?;
    let mut i = at;
    // Up past the other value lines of its group.
    while i > 0 && parse(&lines[i - 1]).is_some() {
        i -= 1;
    }
    let mut block = Vec::new();
    while i > 0 {
        let t = lines[i - 1].trim();
        if t.starts_with(';') || t.starts_with('#') {
            block.push(t.trim_start_matches([';', '#']).trim().to_owned());
            i -= 1;
        } else {
            break;
        }
    }
    if block.is_empty() {
        return None;
    }
    block.reverse();
    Some(block.join(" "))
}

/// launch.ps1's rule for `key`, or `None` when `value` passes (`-notin` and `-notmatch` take any case).
pub fn check(key: &str, value: &str) -> Option<String> {
    let v = value.to_ascii_lowercase();
    let digits = |s: &str, min: usize, max: usize| {
        s.len() >= min && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit()) && !s.starts_with('0')
    };
    match key {
        "frame_rate" if !["30", "40", "60"].contains(&v.as_str()) => {
            Some(format!("frame_rate is 30, 40 or 60, not {value}"))
        }
        "warm_up" if !["used", "all"].contains(&v.as_str()) => Some(format!("warm_up is used or all, not {value}")),
        "monitor" if v != "main" && !digits(&v, 1, 2) => Some(format!("monitor is main or a display's number (as 2), not {value}")),
        "priority" if !["normal", "above", "high"].contains(&v.as_str()) => {
            Some(format!("priority is normal, above or high, not {value}"))
        }
        "ds_triggers" if !["auto", "on", "off"].contains(&v.as_str()) => {
            Some(format!("ds_triggers is auto, on or off, not {value}"))
        }
        "ds_lightbar" if !["default", "red", "amber", "white", "magenta", "off"].contains(&v.as_str()) => {
            Some(format!("ds_lightbar is default, red, amber, white, magenta or off, not {value}"))
        }
        "display_mode" if !["window", "borderless"].contains(&v.as_str()) => {
            Some(format!("display_mode is window or borderless, not {value}"))
        }
        "mfg_unlocker" if !["off", "on"].contains(&v.as_str()) => Some(format!("mfg_unlocker is off or on, not {value}")),
        "stream_budget" if v != "default" && !digits(&v, 1, 7) => {
            Some(format!("stream_budget is default or a number of MB (as 2000), not {value}"))
        }
        "resolution"
            if v != "default"
                && !v.split_once('x').is_some_and(|(w, h)| digits(w, 3, 5) && digits(h, 3, 5)) =>
        {
            Some(format!("resolution is default or a size (as 1920x1080), not {value}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_keeps_layout() {
        let dir = std::env::temp_dir().join(format!("bandaid-launcher-ini-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("options.ini");
        let text = "; head\r\n\r\n; rate\r\nframe_rate   =  60   ; note\r\nresolution = \"default\"\r\n";
        std::fs::write(&path, text).unwrap();
        let mut ini = Ini::load(&path);
        assert_eq!(ini.get("frame_rate"), "60");
        assert_eq!(ini.get("resolution"), "default");
        assert_eq!(ini.get("cache_dir"), "default");
        assert_eq!(ini.help("frame_rate"), "rate");
        ini.set("frame_rate", "40").unwrap();
        ini.set("resolution", "2560x1080").unwrap();
        ini.set("fsr_dir", "D:\\fsr").unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            out,
            "; head\r\n\r\n; rate\r\nframe_rate   =  40   ; note\r\nresolution = \"2560x1080\"\r\nfsr_dir = D:\\fsr\r\n"
        );
        assert!(ini.problems().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rules() {
        assert!(check("frame_rate", "50").is_some());
        assert!(check("frame_rate", "30").is_none());
        assert!(check("stream_budget", "0").is_some());
        assert!(check("stream_budget", "2000").is_none());
        assert!(check("resolution", "3440x1440").is_none());
        assert!(check("resolution", "Default").is_none());
        assert!(check("resolution", "34x1440").is_some());
    }

    #[test]
    fn template_help() {
        let lines = split_lines(TEMPLATE);
        assert!(help_in(&lines, "data_dir").unwrap().starts_with("Where the translated shaders"));
        assert!(help_in(&lines, "fsr_dir").unwrap().starts_with("The folders of the DLSS"));
    }
}
