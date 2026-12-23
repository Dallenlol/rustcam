//! [INPUT]: depends on std::fs; depends on Settings from rustcam-proto and Lut from rustcam-video
//! [OUTPUT]: provides Store
//! [POS]: the only code that touches settings.json and the LUT folder; engine.rs decides when, this file decides how
//! [PROTOCOL]: Update this header on change, then check AGENTS.md

use crate::log;
use rustcam_proto::Settings;
use rustcam_video::Lut;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// A pipe message holds at most 64 KB, so a huge LUT folder is cut short instead of breaking every reply.
const MAX_LIST_BYTES: usize = 40 * 1024;

pub struct Store {
    dir: PathBuf,
    luts: PathBuf,
}

impl Store {
    pub fn open(dir: PathBuf) -> Self {
        let luts = dir.join("luts");
        if let Err(e) = fs::create_dir_all(&luts) {
            log::write(&format!("cannot create {}: {e}", luts.display()));
        }
        Self { dir, luts }
    }

    pub fn lut_dir(&self) -> &Path {
        &self.luts
    }

    // ------------------------------------------------------------- settings
    /// Never fails: a file that cannot be parsed is kept as settings.bad.json and defaults are used.
    pub fn load_settings(&self) -> Settings {
        let path = self.dir.join("settings.json");
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(e) => {
                if e.kind() != ErrorKind::NotFound {
                    log::write(&format!("cannot read settings.json: {e}"));
                }
                return Settings::default();
            }
        };
        match serde_json::from_slice::<Settings>(&text) {
            Ok(mut settings) => {
                settings.lut = settings.lut.filter(|name| is_lut_name(name));
                settings.sanitized()
            }
            Err(e) => {
                log::write(&format!("settings.json is damaged, kept as settings.bad.json: {e}"));
                let _ = fs::rename(&path, self.dir.join("settings.bad.json"));
                Settings::default()
            }
        }
    }

    /// The rename is atomic, so a crash leaves either the old file or the new one.
    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        let fresh = self.dir.join("settings.json.tmp");
        fs::write(&fresh, serde_json::to_vec_pretty(settings)?)?;
        fs::rename(&fresh, self.dir.join("settings.json"))
    }

    // ----------------------------------------------------------------- luts
    /// File names, sorted without regard to case. Read from disk on every call.
    pub fn luts(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.luts)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_file())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| is_lut_name(name))
            .collect();
        names.sort_by_cached_key(|name| name.to_lowercase());
        let mut bytes = 0;
        names
            .into_iter()
            .take_while(|name| {
                bytes += name.len() + 3;
                bytes <= MAX_LIST_BYTES
            })
            .collect()
    }

    pub fn load_lut(&self, name: &str) -> Result<Lut, String> {
        if !is_lut_name(name) {
            return Err(format!("{name} is not the name of a .cube file."));
        }
        let bytes = fs::read(self.luts.join(name)).map_err(|e| format!("Cannot read {name}: {e}"))?;
        parse(&bytes)
    }

    /// Copies a LUT into the folder and returns the name it got there. A different file
    /// that already has the name stays untouched; the new one becomes "name (2).cube".
    pub fn import_lut(&self, source: &Path) -> Result<String, String> {
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| is_lut_name(name))
            .ok_or("Choose a file that ends in .cube.")?;
        let bytes = fs::read(source).map_err(|e| format!("Cannot read {name}: {e}"))?;
        parse(&bytes)?;
        let stem = &name[..name.len() - ".cube".len()];
        for n in 1..100 {
            let name = if n == 1 { name.to_string() } else { format!("{stem} ({n}).cube") };
            let path = self.luts.join(&name);
            let failed = |e: io::Error| format!("Cannot save {name}: {e}");
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    if let Err(e) = file.write_all(&bytes) {
                        let _ = fs::remove_file(&path);
                        return Err(failed(e));
                    }
                    return Ok(name);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    if fs::read(&path).is_ok_and(|old| old == bytes) {
                        return Ok(name);
                    }
                }
                Err(e) => return Err(failed(e)),
            }
        }
        Err(format!("Too many LUTs are called {name}."))
    }
}

/// Some LUT makers write their name in a legacy code page, so invalid UTF-8 is not an error.
fn parse(bytes: &[u8]) -> Result<Lut, String> {
    Lut::parse(&String::from_utf8_lossy(bytes))
}

/// A plain file name: nothing that could lead outside the LUT folder.
fn is_lut_name(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("cube"))
        && !name.contains(['/', '\\', ':'])
        && !name.contains("..")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LUT: &str = "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

    fn store(test: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("rustcam-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::open(dir)
    }

    #[test]
    fn lut_names_stay_inside_the_folder() {
        for good in ["a.cube", "D-Log M to Rec.709.CUBE", "caf\u{e9}.cube"] {
            assert!(is_lut_name(good), "{good}");
        }
        for bad in ["", ".cube", "a.txt", "a.cube.exe", r"..\a.cube", "x/a.cube", r"C:\a.cube", "C:a.cube", "a..cube"] {
            assert!(!is_lut_name(bad), "{bad}");
        }
    }

    #[test]
    fn settings_survive_a_round_trip_and_damage() {
        let store = store("settings");
        assert_eq!(store.load_settings(), Settings::default());
        let settings = Settings { mirror: true, lut: Some("a.cube".into()), ..Default::default() };
        store.save_settings(&settings).unwrap();
        assert_eq!(store.load_settings(), settings);

        fs::write(store.dir.join("settings.json"), r#"{"lut":"..\\evil.cube"}"#).unwrap();
        assert_eq!(store.load_settings().lut, None);

        fs::write(store.dir.join("settings.json"), "{ half a fi").unwrap();
        assert_eq!(store.load_settings(), Settings::default());
        assert_eq!(fs::read(store.dir.join("settings.bad.json")).unwrap(), b"{ half a fi");
        fs::remove_dir_all(&store.dir).unwrap();
    }

    #[test]
    fn import_never_replaces_a_different_lut() {
        let store = store("import");
        let source = store.dir.join("Film.cube");
        fs::write(&source, LUT).unwrap();
        assert_eq!(store.import_lut(&source).unwrap(), "Film.cube");
        assert_eq!(store.import_lut(&source).unwrap(), "Film.cube", "the same file is not copied twice");
        fs::write(&source, format!("# other\n{LUT}")).unwrap();
        assert_eq!(store.import_lut(&source).unwrap(), "Film (2).cube");
        assert_eq!(fs::read_to_string(store.luts.join("Film.cube")).unwrap(), LUT);

        fs::write(&source, "not a lut").unwrap();
        assert!(store.import_lut(&source).is_err());
        assert_eq!(store.luts(), ["Film (2).cube", "Film.cube"]);
        fs::remove_dir_all(&store.dir).unwrap();
    }
}
