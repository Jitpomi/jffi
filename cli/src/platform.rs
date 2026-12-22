use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Match Gradle's wrapper scripts: an explicit JAVA_HOME takes precedence over PATH.
pub(crate) fn java_executable() -> PathBuf {
    java_executable_for(std::env::var_os("JAVA_HOME").as_deref())
}

fn java_executable_for(home: Option<&std::ffi::OsStr>) -> PathBuf {
    match home.filter(|home| !home.is_empty()) {
        Some(home) => {
            Path::new(home)
                .join("bin")
                .join(if cfg!(windows) { "java.exe" } else { "java" })
        }
        None => PathBuf::from("java"),
    }
}

/// Give Gradle the same conventional SDK locations that JFFI discovers for native tools.
/// Explicit environment settings remain authoritative; local.properties still takes precedence in Gradle.
pub(crate) fn configure_android_command(command: &mut Command) {
    if let Some(root) = android_sdk_root() {
        command.env("ANDROID_HOME", root);
    }
}

/// Resolve the SDK consistently for Gradle commands and diagnostics.
pub(crate) fn android_sdk_root() -> Option<PathBuf> {
    for name in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(root) = std::env::var_os(name).filter(|value| !value.is_empty()) {
            return Some(PathBuf::from(root));
        }
    }
    let mut roots = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.extend([
            home.join("Library/Android/sdk"),
            home.join("Android/Sdk"),
            home.join(".android/sdk"),
        ]);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("Android/Sdk"));
    }
    roots.into_iter().find(|root| root.is_dir())
}

/// Supported platforms
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Ios,
    Macos,
    Android,
    Windows,
    Linux,
    Web,
}

impl Platform {
    pub const ALL: [Self; 6] = [
        Self::Ios,
        Self::Macos,
        Self::Android,
        Self::Windows,
        Self::Linux,
        Self::Web,
    ];

    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "ios" => Some(Self::Ios),
            "macos" | "macos-arm64" | "macos-x64" => Some(Self::Macos),
            "android" => Some(Self::Android),
            "windows" => Some(Self::Windows),
            "linux" => Some(Self::Linux),
            "web" => Some(Self::Web),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Macos => "macos",
            Self::Android => "android",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Web => "web",
        }
    }

    pub fn is_host_supported(&self) -> bool {
        match self {
            Self::Ios | Self::Macos => cfg!(target_os = "macos"),
            Self::Windows => cfg!(target_os = "windows"),
            Self::Linux => cfg!(target_os = "linux"),
            Self::Android | Self::Web => true,
        }
    }

    pub fn check_requirements(&self) -> Result<()> {
        crate::setup::setup_platform_for_build(self)
    }
}

/// A JFFI-owned directory shared by native build, run, and packaging.
pub(crate) fn windows_output_dir(platform: &str, release: bool) -> PathBuf {
    Path::new("platforms/windows/bin")
        .join(platform)
        .join(if release { "Release" } else { "Debug" })
        .join("jffi")
}

/// iOS/macOS Xcode project
pub struct XcodeProject {
    pub project_path: PathBuf,
    pub scheme: String,
}

impl XcodeProject {
    pub fn find(platform: Platform) -> Result<Self> {
        let platform_str = platform.as_str();
        let platform_dir = format!("platforms/{}", platform_str);

        // Find .xcodeproj
        let project_path = std::fs::read_dir(&platform_dir)
            .context(format!("Failed to read directory '{}'", platform_dir))?
            .filter_map(|e| e.ok())
            .find(|e| {
                e.path()
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|s| s == "xcodeproj")
                    .unwrap_or(false)
            })
            .map(|e| e.path())
            .context(format!(
                "Could not find .xcodeproj file in '{}'",
                platform_dir
            ))?;

        let scheme = project_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(platform_str)
            .to_string();

        Ok(Self {
            project_path,
            scheme,
        })
    }

    pub fn build(&self, destination: &str, extra_args: &[&str]) -> Result<()> {
        use std::process::Stdio;

        let verbose = std::env::var("JFFI_VERBOSE").is_ok();

        let project_path_str = self
            .project_path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid project path"))?;

        let mut clean_cmd = Command::new("xcodebuild");
        clean_cmd.args([
            "-project",
            project_path_str,
            "-scheme",
            &self.scheme,
            "clean",
        ]);
        if !verbose {
            clean_cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
        let _ = clean_cmd.status();

        let mut build_cmd = Command::new("xcodebuild");
        build_cmd.args(["-project", project_path_str, "-scheme", &self.scheme]);
        if !destination.is_empty() {
            build_cmd.args(["-destination", destination]);
        }
        build_cmd.arg("build");
        build_cmd.args(extra_args);
        if verbose {
            let status = build_cmd
                .status()
                .context("Failed to build with xcodebuild")?;
            if !status.success() {
                anyhow::bail!("xcodebuild failed ({status})");
            }
        } else {
            // Xcode sends compiler diagnostics to both stdout and stderr.
            // Keep successful builds quiet, but preserve all output on failure.
            let output = build_cmd
                .output()
                .context("Failed to build with xcodebuild")?;
            if !output.status.success() {
                anyhow::bail!(
                    "xcodebuild failed ({})\n\nstdout:\n{}\nstderr:\n{}",
                    output.status,
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr),
                );
            }
        }
        Ok(())
    }

    pub fn open(&self) -> Result<()> {
        Command::new("open")
            .arg(&self.project_path)
            .status()
            .context("Failed to open Xcode")?;
        Ok(())
    }
}

/// Android project
pub struct AndroidProject {
    pub project_path: PathBuf,
}

impl AndroidProject {
    pub fn find() -> Result<Self> {
        let path = PathBuf::from("platforms/android");
        if !path.exists() {
            anyhow::bail!("Android project not found at platforms/android");
        }
        Ok(Self { project_path: path })
    }

    pub fn open(&self) -> Result<()> {
        if cfg!(target_os = "macos") && std::env::var_os("JFFI_ANDROID_STUDIO").is_none() {
            let status = Command::new("open")
                .args(["-a", "Android Studio"])
                .arg(&self.project_path)
                .status()?;
            if !status.success() {
                anyhow::bail!("Could not open Android Studio");
            }
        } else {
            let executable = std::env::var_os("JFFI_ANDROID_STUDIO")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    if cfg!(target_os = "windows") {
                        PathBuf::from(
                            std::env::var_os("ProgramFiles")
                                .unwrap_or_else(|| "C:\\Program Files".into()),
                        )
                        .join("Android/Android Studio/bin/studio64.exe")
                    } else {
                        PathBuf::from("android-studio")
                    }
                });
            Command::new(executable)
                .arg(&self.project_path)
                .spawn()
                .context(
                    "Could not launch Android Studio; set JFFI_ANDROID_STUDIO to its executable",
                )?;
        }
        Ok(())
    }

    pub fn find_tool(&self, tool_name: &str) -> Option<String> {
        if Command::new(tool_name).arg("--version").output().is_ok() {
            return Some(tool_name.to_string());
        }

        let home = std::env::var("HOME").ok()?;
        let tool_subdir = if tool_name == "emulator" {
            "emulator"
        } else {
            "platform-tools"
        };

        let mut possible_paths = vec![
            format!("{}/Library/Android/sdk/{}/{}", home, tool_subdir, tool_name),
            format!("{}/Android/Sdk/{}/{}", home, tool_subdir, tool_name),
            format!("{}/.android/sdk/{}/{}", home, tool_subdir, tool_name),
        ];

        if let Ok(sdk_root) = std::env::var("ANDROID_SDK_ROOT") {
            possible_paths.push(format!("{}/{}/{}", sdk_root, tool_subdir, tool_name));
        }
        if let Ok(sdk_home) = std::env::var("ANDROID_HOME") {
            possible_paths.push(format!("{}/{}/{}", sdk_home, tool_subdir, tool_name));
        }

        possible_paths.into_iter().find(|p| Path::new(p).exists())
    }
}

/// iOS Simulator utilities
pub struct IOSSimulator;

impl IOSSimulator {
    pub fn get_available(requested: Option<&str>) -> Result<(String, String)> {
        let output = Command::new("xcrun")
            .args(["simctl", "list", "devices", "available", "--json"])
            .output()
            .context("Failed to list simulators")?;
        if !output.status.success() {
            anyhow::bail!(
                "simctl list devices failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let devices = serde_json::from_slice(&output.stdout)?;
        if let Some(found) = select_ios_simulator(&devices, requested)? {
            return Ok(found);
        }
        if !requested.is_some_and(|s| s.eq_ignore_ascii_case("iphone")) {
            anyhow::bail!("No available iOS simulator matches the requested ID, family, or name; use `xcrun simctl list devices available` to see installed simulators");
        }

        let runtimes = simctl_output(&["list", "runtimes", "--json"])?;
        let inventory = serde_json::from_slice(&runtimes)?;
        let (name, model, runtime) = standard_iphone(&inventory).context(
            "Install an iOS runtime supporting a standard iPhone in Xcode Settings > Components",
        )?;
        let created = simctl_output(&["create", name, model, runtime])?;
        let id = std::str::from_utf8(&created)?.trim();
        anyhow::ensure!(!id.is_empty(), "simctl create returned no simulator ID");
        println!("  → Created {name} ({runtime})");
        Ok((name.to_owned(), id.to_owned()))
    }

    pub fn boot(&self, uuid: &str) -> Result<()> {
        // Boot is harmless if already booted; bootstatus is the authoritative readiness check.
        let _ = Command::new("xcrun")
            .args(["simctl", "boot", uuid])
            .output();
        let status = Command::new("xcrun")
            .args(["simctl", "bootstatus", uuid, "-b"])
            .status()?;
        if !status.success() {
            anyhow::bail!("Simulator {} did not boot", uuid);
        }
        Ok(())
    }

    pub fn open_app(&self) -> Result<()> {
        // Launch Services may not know about Simulator after an Xcode update.
        // Prefer the app bundled with the currently selected developer directory.
        if let Ok(output) = Command::new("xcode-select").arg("-p").output() {
            if output.status.success() {
                let developer_dir = String::from_utf8_lossy(&output.stdout);
                let developer_dir = Path::new(developer_dir.trim());
                let mut apps = vec![developer_dir.join("Applications/Simulator.app")];
                if let Some(contents) = developer_dir.parent() {
                    apps.push(contents.join("Applications/DeviceHub.app"));
                    apps.push(contents.join("Applications/Simulator.app"));
                }
                for app in apps {
                    if app.is_dir()
                        && Command::new("open")
                            .arg(&app)
                            .output()
                            .is_ok_and(|output| output.status.success())
                    {
                        return Ok(());
                    }
                }
            }
        }
        if !Command::new("open")
            .args(["-a", "Simulator"])
            .output()
            .is_ok_and(|output| output.status.success())
        {
            // simctl can install and launch apps without the graphical Simulator.
            // A missing launcher or window app must not prevent those operations.
            eprintln!("  Warning: Could not open the Simulator window. Continuing with simctl; the app will run without a Simulator window. Check that your Xcode installation includes Simulator or Device Hub.");
        }
        Ok(())
    }

    pub fn install_app(&self, uuid: &str, app_path: &Path) -> Result<()> {
        let app_path_str = app_path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid app path"))?;
        let status = Command::new("xcrun")
            .args(["simctl", "install", uuid, app_path_str])
            .status()
            .context("Failed to install app")?;

        if !status.success() {
            anyhow::bail!("Failed to install app in simulator");
        }
        Ok(())
    }

    pub fn launch_app(&self, uuid: &str, bundle_id: &str) -> Result<()> {
        let status = Command::new("xcrun")
            .args(["simctl", "launch", uuid, bundle_id])
            .status()
            .context("Failed to launch app")?;

        if !status.success() {
            anyhow::bail!("Failed to launch app in simulator");
        }
        Ok(())
    }
}

fn simctl_output(args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("xcrun")
        .arg("simctl")
        .args(args)
        .output()
        .context("Failed to run simctl")?;
    anyhow::ensure!(
        out.status.success(),
        "simctl {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(out.stdout)
}

fn is_standard_iphone(model: &str) -> bool {
    model.starts_with("com.apple.CoreSimulator.SimDeviceType.iPhone-") && !model.contains("-Duo")
}

fn standard_iphone(inventory: &serde_json::Value) -> Option<(&str, &str, &str)> {
    inventory["runtimes"]
        .as_array()?
        .iter()
        .filter_map(|runtime| {
            let id = runtime["identifier"].as_str()?;
            if !id.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-")
                || runtime["isAvailable"] != true
            {
                return None;
            }
            let version = runtime["version"]
                .as_str()?
                .split('.')
                .map(str::parse::<u32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            let models = runtime["supportedDeviceTypes"].as_array()?;
            let model = models
                .iter()
                .filter_map(|device| {
                    let model = device["identifier"].as_str()?;
                    let name = device["name"].as_str()?;
                    is_standard_iphone(model).then_some((name, model, id))
                })
                .max_by_key(|(name, _, _)| {
                    name.strip_prefix("iPhone ")
                        .and_then(|n| n.parse::<u32>().ok())
                })?;
            Some((version, model))
        })
        .max_by_key(|(version, _)| version.clone())
        .map(|(_, model)| model)
}

fn select_ios_simulator(
    value: &serde_json::Value,
    requested: Option<&str>,
) -> Result<Option<(String, String)>> {
    let devices = value
        .get("devices")
        .and_then(|v| v.as_object())
        .context("Invalid simctl devices JSON")?;
    let mut candidates = Vec::new();
    for (runtime, entries) in devices {
        if !runtime.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-") {
            continue;
        }
        for device in entries.as_array().into_iter().flatten() {
            if device.get("isAvailable").and_then(|v| v.as_bool()) != Some(true) {
                continue;
            }
            let Some(id) = device.get("udid").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(name) = device.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let model = device["deviceTypeIdentifier"].as_str().unwrap_or_default();
            if let Some(selector) = requested {
                let matches = match selector.to_ascii_lowercase().as_str() {
                    "iphone" => is_standard_iphone(model),
                    "duo" => model.ends_with(".iPhone-Duo"),
                    "ipad" => model.contains(".iPad") || name.eq_ignore_ascii_case(selector),
                    _ => selector == id || name.eq_ignore_ascii_case(selector),
                };
                if !matches {
                    continue;
                }
            }
            candidates.push((
                device.get("state").and_then(|v| v.as_str()) != Some("Booted"),
                name.to_string(),
                id.to_string(),
            ));
        }
    }
    candidates.sort();
    Ok(candidates
        .into_iter()
        .next()
        .map(|(_, name, id)| (name, id)))
}

#[cfg(test)]
mod simulator_tests {
    use super::*;
    #[test]
    fn java_home_selection_preserves_paths_and_falls_back_only_when_unset() {
        let home = Path::new("jdk with spaces");
        assert_eq!(
            java_executable_for(Some(home.as_os_str())),
            home.join("bin")
                .join(if cfg!(windows) { "java.exe" } else { "java" })
        );
        assert_eq!(java_executable_for(None), PathBuf::from("java"));
        assert_eq!(
            java_executable_for(Some(std::ffi::OsStr::new(""))),
            PathBuf::from("java")
        );
    }

    #[test]
    fn selects_requested_family_or_exact_name() {
        let devices = serde_json::json!({"devices": {
            "com.apple.CoreSimulator.SimRuntime.iOS-18-2": [
                {"name":"iPhone 16", "udid":"phone", "deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-16", "isAvailable":true, "state":"Booted"},
                {"name":"iPad Pro", "udid":"pad", "deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPad-Pro", "isAvailable":true, "state":"Shutdown"}]
        }});
        for selector in ["ipad", "IPAD", "iPad Pro", "pad"] {
            assert_eq!(
                select_ios_simulator(&devices, Some(selector))
                    .unwrap()
                    .unwrap()
                    .1,
                "pad"
            );
        }
        assert_eq!(
            select_ios_simulator(&devices, Some("iphone"))
                .unwrap()
                .unwrap()
                .1,
            "phone"
        );
        assert!(select_ios_simulator(&devices, Some("missing"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn selects_ipad_and_excludes_other_runtimes() {
        let devices = serde_json::json!({"devices": {
            "com.apple.CoreSimulator.SimRuntime.iOS-27-0": [
                {"name":"iPhone", "udid":"phone", "isAvailable":true, "state":"Shutdown"},
                {"name":"iPad", "udid":"pad", "isAvailable":true, "state":"Booted"}],
            "com.apple.CoreSimulator.SimRuntime.tvOS-27-0": [
                {"name":"TV", "udid":"tv", "isAvailable":true, "state":"Booted"}]
        }});
        assert_eq!(
            select_ios_simulator(&devices, None).unwrap().unwrap().1,
            "pad"
        );
        assert_eq!(
            select_ios_simulator(&devices, Some("phone"))
                .unwrap()
                .unwrap()
                .1,
            "phone"
        );
        assert!(select_ios_simulator(&devices, Some("tv"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn iphone_skips_booted_duo_even_when_renamed() {
        let mut devices = serde_json::json!({"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-27-1":[
            {"name":"iPhone","udid":"fold","deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-Duo","isAvailable":true,"state":"Booted"}
        ]}});
        assert!(select_ios_simulator(&devices, Some("iphone"))
            .unwrap()
            .is_none());
        for selector in ["duo", "fold"] {
            assert_eq!(
                select_ios_simulator(&devices, Some(selector))
                    .unwrap()
                    .unwrap()
                    .1,
                "fold"
            );
        }
        devices["devices"]["com.apple.CoreSimulator.SimRuntime.iOS-18-4"] = serde_json::json!([
            {"name":"QA","udid":"regular","deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-16","isAvailable":true,"state":"Shutdown"}
        ]);
        assert_eq!(
            select_ios_simulator(&devices, Some("iPhone"))
                .unwrap()
                .unwrap()
                .1,
            "regular"
        );
    }

    #[test]
    fn creates_on_newest_compatible_available_runtime() {
        let runtime = |version: &str, model: &str, available: bool| {
            serde_json::json!({
                "identifier": format!("com.apple.CoreSimulator.SimRuntime.iOS-{version}"),
                "version":version,"isAvailable":available,"supportedDeviceTypes":[{
                    "name":format!("iPhone {model}"),"identifier":format!("com.apple.CoreSimulator.SimDeviceType.iPhone-{model}")
                }]
            })
        };
        let inventory = serde_json::json!({"runtimes":[runtime("27","Duo",true),runtime("19","17",false),runtime("18.10","16",true),runtime("18.4","15",true)]});
        assert_eq!(standard_iphone(&inventory).unwrap().0, "iPhone 16");
        assert!(
            standard_iphone(&serde_json::json!({"runtimes":[runtime("27","Duo",true)]})).is_none()
        );
    }
}
