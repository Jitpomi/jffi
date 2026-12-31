use anyhow::{Context, Result};
use include_dir::{include_dir, Dir};
use std::path::PathBuf;

static EMBEDDED_TEMPLATES: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/templates");

pub fn find_templates_dir() -> Result<PathBuf> {
    let development = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates");
    if std::env::var("JFFI_FORCE_EMBEDDED_TEMPLATES").as_deref() != Ok("1") && development.is_dir()
    {
        return Ok(development);
    }

    // A patched CLI may share its version with an earlier local installation.
    // Never reuse its cached web dependencies after the manifest changes.
    let destination = std::env::temp_dir().join(template_cache_name(include_bytes!(
        "../templates/hello/platforms/web/package.json"
    )));
    if !destination.is_dir() {
        std::fs::create_dir_all(&destination).with_context(|| {
            format!(
                "Failed to create template cache at {}",
                destination.display()
            )
        })?;
        EMBEDDED_TEMPLATES.extract(&destination).with_context(|| {
            format!(
                "Failed to extract embedded templates to {}",
                destination.display()
            )
        })?;
    }
    Ok(destination)
}

fn template_cache_name(manifest: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    manifest.hash(&mut hash);
    include_bytes!("../templates/hello/manifest.toml").hash(&mut hash);
    format!(
        "jffi-{}-templates-{:x}",
        env!("CARGO_PKG_VERSION"),
        hash.finish()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_web_template_pins_patched_vite() {
        let manifest = EMBEDDED_TEMPLATES
            .get_file("hello/platforms/web/package.json")
            .unwrap()
            .contents();
        let package: serde_json::Value = serde_json::from_slice(manifest).unwrap();
        let vite = package["devDependencies"]["vite"].as_str().unwrap();
        let parts: Vec<u32> = vite.split('.').map(|s| s.parse().unwrap()).collect();
        // GHSA-p4f5-76q4-ffq7
        assert_eq!(parts.len(), 3);
        assert!(parts.as_slice() >= &[8, 3, 7], "unsafe Vite pin {vite}");
        assert_eq!(
            manifest,
            include_bytes!("../templates/hello/platforms/web/package.json")
        );
    }

    #[test]
    fn changing_web_dependencies_invalidates_same_version_cache() {
        let current = include_bytes!("../templates/hello/platforms/web/package.json");
        let mut package: serde_json::Value = serde_json::from_slice(current).unwrap();
        let patched = serde_json::to_vec(&package).unwrap();
        package["devDependencies"]["vite"] = "8.3.5".into();
        let old = serde_json::to_vec(&package).unwrap();
        assert_ne!(template_cache_name(&patched), template_cache_name(&old));
    }
}
