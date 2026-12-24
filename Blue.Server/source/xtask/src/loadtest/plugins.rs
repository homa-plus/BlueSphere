//! The plugins of a load test (`--plugin <folder>`): what cargo builds for them and the folder the
//! server gets.

use std::path::Path;

use serde_json::json;

use super::{PluginSpec, StagedPlugin, set_key};
use crate::Result;

/// The package of a plugin folder that is a crate (`Cargo.toml` in it), to build its library.
pub(super) fn package_name(dir: &Path) -> Result<Option<String>> {
    let manifest = dir.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(None);
    }
    let text =
        std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let value: toml::Table = text
        .parse()
        .map_err(|e| format!("{}: {e}", manifest.display()))?;
    value
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
        .map(|name| Some(name.to_owned()))
        .ok_or_else(|| format!("{}: no package name", manifest.display()))
}

/// The file name of the library a plugin folder's `plugin.toml` names.
pub(super) fn library_file(dir: &Path) -> Result<String> {
    let path = dir.join("plugin.toml");
    std::fs::read_to_string(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .parse::<toml::Table>()
        .map_err(|e| format!("{}: {e}", path.display()))?
        .get("library")
        .and_then(toml::Value::as_str)
        .map(|library| format!("lib{library}.so"))
        .ok_or_else(|| format!("{}: no library", path.display()))
}

/// Copies a plugin's files into `<out>/<folder name>`: `plugin.toml`, the library it names
/// (from the folder, else from `bin_dir` where cargo built it) and `config.toml` (if any)
/// with the `--plugin-set` lines set.
pub(super) fn stage_plugin(spec: &PluginSpec, bin_dir: &Path, out: &Path) -> Result<StagedPlugin> {
    let dir = &spec.dir;
    let name = dir
        .canonicalize()
        .ok()
        .and_then(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|n| !n.is_empty() && !n.starts_with('.'))
        .ok_or_else(|| format!("--plugin {}: not a plugin folder", dir.display()))?;
    let manifest_path = dir.join("plugin.toml");
    let file = library_file(dir)?;
    let source = [dir.join(&file), bin_dir.join(&file)]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| format!("--plugin {}: no {file} (build the plugin)", dir.display()))?;
    let staged = out.join(&name);
    let _ = std::fs::remove_dir_all(&staged);
    std::fs::create_dir_all(&staged).map_err(|e| format!("{}: {e}", staged.display()))?;
    let copy = |from: &Path, to: &str| {
        std::fs::copy(from, staged.join(to))
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", from.display()))
    };
    copy(&manifest_path, "plugin.toml")?;
    copy(&source, &file)?;
    let config = std::fs::read_to_string(dir.join("config.toml")).unwrap_or_default();
    let config = spec
        .set
        .iter()
        .fold(config, |config, line| set_key(&config, line));
    if !config.is_empty() {
        crate::write(&staged.join("config.toml"), &config)?;
    }
    println!("plugin {name}: {}", source.display());
    Ok(StagedPlugin {
        info: json!({ "name": name, "set": spec.set }),
        name,
        dir: staged,
    })
}
