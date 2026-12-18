//! `~/.ryter/models.toml`: what both screens save about models, so none of
//! it has to be typed into `config.toml`: a model's context window, its
//! price, and whether Ryter pulls the public price catalog.
//!
//! It is read after `config.toml` and before a trusted project's file,
//! as `settings.toml` is: a choice made on a screen wins over the same key
//! in `config.toml`, and a project that sets its own value still wins.
//! Only the models named here are changed; every other `[context_windows]`
//! and `[pricing]` row in `config.toml` stands.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Config, PriceOverride};
use crate::error::{Error, Result};

/// The file's tables. Each is the user's own overrides only, never a copy
/// of what `config.toml` says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelsFile {
    /// The schema mark ([`crate::schema`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<u32>,
    /// `[spend] catalog`: pull the public price catalog (models.dev) once
    /// a day. Absent: `config.toml`'s word, on by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog: Option<bool>,
    /// `[context_windows]`: a model's window in tokens.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub context_windows: BTreeMap<String, u64>,
    /// `[pricing."<model>"]`: USD per million tokens.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub pricing: BTreeMap<String, PriceOverride>,
}

/// `~/.ryter/models.toml`.
pub fn models_path(home: &Path) -> PathBuf {
    home.join("models.toml")
}

/// The file as saved, or empty when there is none or it does not read.
pub fn load_models_file(home: &Path) -> ModelsFile {
    fs::read_to_string(models_path(home))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

/// Write the file whole. `config.toml` is not touched.
pub fn save_models_file(home: &Path, file: &ModelsFile) -> Result<()> {
    fs::create_dir_all(home).map_err(|e| Error::Config(e.to_string()))?;
    let mut file = file.clone();
    file.schema = Some(crate::schema::WRITES);
    let body = toml::to_string(&file).map_err(|e| Error::Config(e.to_string()))?;
    fs::write(models_path(home), body).map_err(|e| Error::Config(e.to_string()))
}

/// Lay the file over `cfg`. Leniently: a file that does not read changes
/// nothing, and a window of zero (which `config.toml` refuses) is left out
/// rather than stopping Ryter from starting.
pub(super) fn apply_models_file(cfg: &mut Config, path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(file) = toml::from_str::<ModelsFile>(&text) else {
        return;
    };
    if let Some(on) = file.catalog {
        cfg.spend.catalog = on;
    }
    for (model, window) in file.context_windows {
        if window > 0 {
            cfg.context_windows.insert(model, window);
        }
    }
    for (model, price) in file.pricing {
        cfg.pricing.insert(model, price);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_at;

    /// The file wins over `config.toml` model by model, a trusted
    /// project's own value wins over the file, and a bad row is left out.
    #[test]
    fn the_file_lays_over_config_toml_and_under_a_project() {
        let home = tempfile::tempdir().unwrap();
        let config = "[context_windows]\n\"a\" = 1000\n\"b\" = 2000\n\n[spend]\ncatalog = true\n";
        fs::write(home.path().join("config.toml"), config).unwrap();
        fs::write(
            models_path(home.path()),
            "catalog = false\n\n[context_windows]\na = 5000\nzero = 0\n\n[pricing.a]\ninput_per_million = 1.0\noutput_per_million = 2.0\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), None, false).unwrap();
        assert_eq!(cfg.context_windows["a"], 5000);
        assert_eq!(
            cfg.context_windows["b"], 2000,
            "config.toml's other rows stand"
        );
        assert!(!cfg.context_windows.contains_key("zero"));
        assert_eq!(cfg.pricing["a"].output_per_million, Some(2.0));
        assert!(!cfg.spend.catalog);

        let project = tempfile::tempdir().unwrap();
        fs::create_dir_all(project.path().join(".ryter")).unwrap();
        fs::write(
            project.path().join(".ryter/config.toml"),
            "[context_windows]\na = 7000\n",
        )
        .unwrap();
        let cfg = load_at(home.path(), Some(project.path()), true).unwrap();
        assert_eq!(cfg.context_windows["a"], 7000);
        assert_eq!(
            fs::read_to_string(home.path().join("config.toml")).unwrap(),
            config
        );
    }

    #[test]
    fn a_save_is_marked_and_reads_back() {
        let home = tempfile::tempdir().unwrap();
        let mut f = ModelsFile::default();
        f.context_windows.insert("x".into(), 9);
        f.catalog = Some(true);
        save_models_file(home.path(), &f).unwrap();
        let back = load_models_file(home.path());
        assert_eq!(back.schema, Some(crate::schema::WRITES));
        assert_eq!(back.context_windows, f.context_windows);
        assert_eq!(back.catalog, Some(true));
        // A newer Ryter's file is refused, not read wrong.
        fs::write(models_path(home.path()), "schema = 99\n").unwrap();
        assert!(load_at(home.path(), None, false).is_err());
    }
}
