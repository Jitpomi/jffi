use anyhow::{Context, Result};
use colored::*;
use std::process::Command;

use crate::platform::Platform;

// A project can wrap the build to record its inputs and outputs before launching.
// Use an argument vector and keep ordinary builds unchanged to avoid recursion.
fn project_command(
    hook: &str,
    manifest: &std::path::Path,
    platform: &str,
    release: bool,
) -> Result<Option<Command>> {
    if !manifest.exists() {
        return Ok(None);
    }
    let doc: toml::Value = toml::from_str(&std::fs::read_to_string(manifest)?)?;
    let Some(spec) = ["workspace", "metadata", "jffi", hook, platform]
        .iter()
        .try_fold(&doc, |v, k| v.get(*k))
    else {
        return Ok(None);
    };
    let args: Vec<String> = spec
        .clone()
        .try_into()
        .context("Expected project command argument list")?;
    let (program, args) = args.split_first().context("Empty project command")?;
    let mut cmd = Command::new(program);
    cmd.args(args).arg(platform);
    if release {
        cmd.arg("--release");
    }
    Ok(Some(cmd))
}

pub fn run_project(
    platform_str: &str,
    selector: Option<&str>,
    release: bool,
    device_id: Option<&str>,
    ad_hoc: bool,
) -> Result<()> {
    let device = selector == Some("physical");
    let named = selector.filter(|_| !device);
    if named.is_some() && device_id.is_some() {
        anyhow::bail!("Use either --device <family/name> or --device-id, not both");
    }
    let platform = Platform::from_str(platform_str)
        .ok_or_else(|| anyhow::anyhow!("Unknown platform: {}", platform_str))?;

    if ad_hoc && (platform != Platform::Macos || release) {
        anyhow::bail!("--ad-hoc requires a macOS debug run");
    }
    if !platform.is_host_supported() {
        anyhow::bail!("{} cannot be run on this host", platform.as_str());
    }
    if (selector.is_some() || device_id.is_some())
        && !matches!(platform, Platform::Ios | Platform::Android)
    {
        anyhow::bail!("--device and --device-id apply only to iOS and Android");
    }
    if device && platform == Platform::Ios && device_id.is_none() {
        anyhow::bail!(
            "Physical iOS runs require --device-id <UDID>; use xcrun devicectl list devices"
        );
    }
    let resolved_id = if platform == Platform::Ios {
        named
            .map(|name| crate::platform::IOSSimulator::get_available(Some(name)).map(|(_, id)| id))
            .transpose()?
    } else {
        None
    };
    let device_id = resolved_id.as_deref().or(device_id);
    let target_desc = if device && platform == Platform::Ios {
        "iOS Device"
    } else {
        platform.as_str()
    };
    println!(
        "{}",
        format!("🚀 Running on {}...", target_desc)
            .bright_green()
            .bold()
    );
    println!();

    // Sync configurations to native projects before run
    let config = crate::config::load_config()?;
    if !config
        .platforms
        .enabled
        .iter()
        .any(|enabled| enabled == platform.as_str())
    {
        anyhow::bail!(
            "Platform '{}' is not enabled in jffi.toml",
            platform.as_str()
        );
    }
    // A custom runner owns both build and launch. Never relaunch the native
    // default target after it finishes, even if the runner fails.
    if let Some(mut runner) = project_command(
        "run",
        std::path::Path::new("Cargo.toml"),
        platform.as_str(),
        release,
    )? {
        if ad_hoc {
            runner.arg("--ad-hoc");
        }
        return checked_status(&mut runner, "Project runner");
    }
    crate::commands::build::sync_configs_to_platforms(&config, &[platform.as_str()])?;

    if let Some(mut build) = project_command(
        "run-build",
        std::path::Path::new("Cargo.toml"),
        platform.as_str(),
        release,
    )? {
        let status = build.status().context("Starting project run build")?;
        if !status.success() {
            anyhow::bail!("Project run build failed ({status})");
        }
    } else {
        crate::commands::build::build_project(
            Some(platform_str.to_string()),
            false,
            release,
            device && platform == Platform::Ios,
            false,
        )?;
    }

    println!();
    println!(
        "{}",
        format!("▶️  Launching {}...", target_desc)
            .bright_cyan()
            .bold()
    );

    match platform {
        Platform::Ios if device => run_ios_device(release, device_id),
        Platform::Ios => run_ios(release, device_id),
        Platform::Macos => run_macos(release, ad_hoc),
        Platform::Android => run_android(release, device, device_id, named),
        Platform::Windows => run_windows(release),
        Platform::Linux => run_linux(release),
        Platform::Web => run_web(),
    }
}

fn run_ios_device(release: bool, device_id: Option<&str>) -> Result<()> {
    use crate::platform::XcodeProject;

    println!("  {} Finding Xcode project...", "→".bright_blue());
    let project = XcodeProject::find(crate::platform::Platform::Ios)?;

    let id = device_id.context("Pass --device-id <identifier> from `xcrun devicectl list devices` for a physical iOS device")?;
    let destination = format!("id={}", id);
    project.build(
        &destination,
        &[
            "-configuration",
            native_configuration(release),
            "-derivedDataPath",
            "target/jffi/xcode/ios-device",
            "-allowProvisioningUpdates",
        ],
    )?;
    let app = std::path::PathBuf::from("target/jffi/xcode/ios-device/Build/Products")
        .join(format!("{}-iphoneos", native_configuration(release)))
        .join(format!("{}.app", project.scheme));
    let config = crate::config::load_config()?;
    let bundle_id = config
        .bundle
        .as_ref()
        .and_then(|b| b.identifier.as_deref())
        .unwrap_or(&config.platforms.ios.bundle_id);
    checked_status(
        Command::new("xcrun")
            .args(["devicectl", "device", "install", "app", "--device", id])
            .arg(&app),
        "iOS device installation",
    )?;
    checked_status(
        Command::new("xcrun").args([
            "devicectl",
            "device",
            "process",
            "launch",
            "--device",
            id,
            bundle_id,
        ]),
        "iOS device launch",
    )?;
    Ok(())
}

fn run_ios(release: bool, device_id: Option<&str>) -> Result<()> {
    use crate::platform::{IOSSimulator, XcodeProject};

    println!("  {} Finding Xcode project...", "→".bright_blue());
    let project = XcodeProject::find(crate::platform::Platform::Ios)?;

    println!("  {} Finding available simulator...", "→".bright_blue());
    let (simulator_name, simulator_id) = IOSSimulator::get_available(device_id)?;
    println!(
        "  {} Using simulator: {}",
        "→".bright_blue(),
        simulator_name
    );

    println!(
        "  {} Building and launching in simulator...",
        "→".bright_blue()
    );

    let destination = format!("platform=iOS Simulator,id={}", simulator_id);
    project.build(
        &destination,
        &[
            "CODE_SIGN_IDENTITY=-",
            "-configuration",
            native_configuration(release),
            "-derivedDataPath",
            "target/jffi/xcode/ios",
        ],
    )?;

    let app_name = &project.scheme;

    println!("  {} Launching app in simulator...", "→".bright_blue());

    // Find the built app
    let app_path = apple_app_path("ios", app_name, release);

    // Use simulator abstraction
    let sim = IOSSimulator;
    sim.boot(&simulator_id)?;
    sim.open_app()?;

    // Get bundle ID from config
    let config = crate::config::load_config()?;
    let bundle_id = config
        .bundle
        .as_ref()
        .and_then(|b| b.identifier.clone())
        .unwrap_or_else(|| config.platforms.ios.bundle_id.clone());

    // Install and launch with retry logic
    for attempt in 0..3 {
        sim.install_app(&simulator_id, &app_path)?;

        match sim.launch_app(&simulator_id, &bundle_id) {
            Ok(_) => break,
            Err(e) if attempt < 2 => {
                eprintln!("  ⚠ Launch failed (attempt {}/3): {}", attempt + 1, e);
                eprintln!("  → Cleaning up and retrying...");
                let _ = Command::new("xcrun")
                    .args(["simctl", "uninstall", &simulator_id, &bundle_id])
                    .status();
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            Err(e) => return Err(e),
        }
    }

    println!();
    println!("{}", "  ✅ App launched in simulator!".green());

    Ok(())
}

fn launcher_component<'a>(package: &str, output: &'a str) -> Option<&'a str> {
    output.lines().map(str::trim).find(|line| {
        line.split_once('/').is_some_and(|(id, class)| {
            id == package
                && !class.is_empty()
                && class
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'$'))
        })
    })
}

fn valid_application_id(id: &str) -> bool {
    id.contains('.')
        && id.split('.').all(|part| {
            part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

fn android_application_id(metadata: &str) -> Result<String> {
    let value: serde_json::Value = serde_json::from_str(metadata)?;
    let id = value["applicationId"]
        .as_str()
        .context("Missing APK applicationId")?;
    anyhow::ensure!(valid_application_id(id), "Invalid APK applicationId");
    Ok(id.to_owned())
}

fn checked_package(metadata: Option<&str>, inspected: Option<&str>) -> Result<String> {
    let declared = metadata.and_then(|s| android_application_id(s).ok());
    if let Some(actual) = inspected {
        anyhow::ensure!(valid_application_id(actual), "Invalid APK package name");
        if let Some(expected) = declared {
            anyhow::ensure!(
                actual == expected,
                "APK and Gradle application IDs disagree. Clean and rebuild before installing."
            );
        }
        return Ok(actual.to_owned());
    }
    declared.context("Cannot identify APK before installation. Install Android SDK build-tools or regenerate output-metadata.json.")
}

fn apk_package(apk: &std::path::Path) -> Result<String> {
    let metadata = std::fs::read_to_string(apk.with_file_name("output-metadata.json")).ok();
    let tool = if cfg!(windows) { "aapt2.exe" } else { "aapt2" };
    let mut tools: Vec<_> = crate::platform::android_sdk_root()
        .and_then(|sdk| std::fs::read_dir(sdk.join("build-tools")).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join(tool))
        .filter(|path| path.is_file())
        .collect();
    tools.sort();
    tools.reverse();
    tools.push(tool.into());
    for path in tools {
        if let Ok(output) = Command::new(path)
            .args(["dump", "packagename"])
            .arg(apk)
            .output()
        {
            if output.status.success() {
                let id = String::from_utf8(output.stdout)?;
                return checked_package(metadata.as_deref(), Some(id.trim()));
            }
        }
    }
    checked_package(metadata.as_deref(), None)
}

fn run_android(
    release: bool,
    physical: bool,
    device_id: Option<&str>,
    selector: Option<&str>,
) -> Result<()> {
    use crate::platform::AndroidProject;

    println!("  {} Preparing Android device...", "→".bright_blue());

    let android = AndroidProject::find()?;

    let adb_cmd = android
        .find_tool("adb")
        .context("adb not found. Install Android SDK platform-tools.")?;
    let get_serial = |adb_path: &str| -> Result<Option<String>> {
        let output = Command::new(adb_path).arg("devices").output()?;
        if !output.status.success() {
            anyhow::bail!("adb devices failed");
        }
        let devices = String::from_utf8_lossy(&output.stdout);
        if let Some(selector) = selector {
            if selector == "emulator" {
                return select_android_device(&devices, false, None);
            }
            if let Some(id) = select_android_device(&devices, false, Some(selector))? {
                return Ok(Some(id));
            }
            let mut matches = Vec::new();
            for line in devices.lines() {
                let fields: Vec<_> = line.split_whitespace().collect();
                if fields.len() < 2 || fields[1] != "device" || !fields[0].starts_with("emulator-")
                {
                    continue;
                }
                let output = Command::new(adb_path)
                    .args(["-s", fields[0], "emu", "avd", "name"])
                    .output()?;
                if output.status.success()
                    && String::from_utf8_lossy(&output.stdout).lines().next() == Some(selector)
                {
                    matches.push(fields[0].to_string());
                }
            }
            if matches.len() > 1 {
                anyhow::bail!(
                    "Multiple emulators match {selector}; pass --device-id with an adb serial"
                );
            }
            return Ok(matches.pop());
        }
        select_android_device(&devices, physical, device_id)
    };
    let mut serial = get_serial(&adb_cmd)?;
    if serial.is_none() && (physical || device_id.is_some()) {
        anyhow::bail!(
            "Requested Android device is not connected and authorized; check `adb devices`"
        );
    }
    if let Some(ref s) = serial {
        println!(
            "  {} Using Android device: {}",
            "→".bright_blue(),
            s.bright_cyan()
        );
    } else {
        let emulator_cmd = android
            .find_tool("emulator")
            .context("No running emulator; install an Android Virtual Device in Android Studio")?;
        // Check if emulator is available
        let emulator_output = Command::new(&emulator_cmd)
            .arg("-list-avds")
            .output()
            .context("Failed to list Android Virtual Devices")?;

        let avds = String::from_utf8_lossy(&emulator_output.stdout);
        let avd_list: Vec<&str> = avds.lines().filter(|l| !l.is_empty()).collect();

        if avd_list.is_empty() {
            anyhow::bail!(
                "No Android Virtual Devices (AVDs) found.\n\
                Create one using: Android Studio > Tools > Device Manager > Create Device"
            );
        }

        let avd_name = select_android_avd(&avd_list, selector)?;
        println!(
            "  {} Available AVDs: {}",
            "→".bright_blue(),
            avd_list.join(", ")
        );
        println!(
            "  {} Starting emulator: {}...",
            "→".bright_blue(),
            avd_name.bright_cyan()
        );

        // Start emulator in background
        Command::new(&emulator_cmd)
            .arg("-avd")
            .arg(avd_name)
            .arg("-no-snapshot-load")
            .spawn()
            .context("Failed to start emulator")?;

        // Wait a bit for emulator to start
        println!("  {} Waiting for emulator to boot...", "→".bright_blue());
        std::thread::sleep(std::time::Duration::from_secs(5));

        serial = get_serial(&adb_cmd)?;
    }

    let mut ready = false;
    // Wait for device to be ready
    for i in 1..=30 {
        if serial.is_none() {
            serial = get_serial(&adb_cmd)?;
        }

        if serial.is_none() {
            std::thread::sleep(std::time::Duration::from_secs(1));
            continue;
        }
        let mut check_cmd = Command::new(&adb_cmd);
        if let Some(ref s) = serial {
            check_cmd.args(["-s", s]);
        }
        check_cmd.args(["shell", "getprop", "sys.boot_completed"]);

        if let Ok(output) = check_cmd.output() {
            if String::from_utf8_lossy(&output.stdout).trim() == "1" {
                ready = true;
                break;
            }
        }

        if i % 5 == 0 {
            println!("  {} Still waiting... ({}/30s)", "→".bright_blue(), i);
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }

    if !ready {
        anyhow::bail!("Android device did not finish booting within 30 seconds");
    }

    println!("  {} Building APK with Gradle...", "→".bright_blue());

    // Build APK using gradlew
    let android_dir = std::path::Path::new("platforms/android");

    let gradlew_path = android_dir.join(if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    });
    if !gradlew_path.exists() {
        println!("  {} Generating Gradle wrapper...", "→".bright_blue());
        let wrapper_jar = "gradle/wrapper/gradle-wrapper.jar";
        if android_dir.join(wrapper_jar).exists() {
            let mut wrapper_cmd = Command::new(crate::platform::java_executable());
            crate::platform::configure_android_command(&mut wrapper_cmd);
            let wrapper_status = wrapper_cmd
                .args([
                    "-classpath",
                    wrapper_jar,
                    "org.gradle.wrapper.GradleWrapperMain",
                    "wrapper",
                ])
                .current_dir(android_dir)
                .status()
                .context("Failed to generate Gradle wrapper using Java")?;
            if !wrapper_status.success() {
                println!(
                    "  {} Warning: Failed to generate Gradle wrapper",
                    "⚠".yellow()
                );
            } else if !cfg!(windows) {
                let _ = Command::new("chmod")
                    .args(["+x", "gradlew"])
                    .current_dir(android_dir)
                    .status();
            }
        } else {
            println!(
                "  {} Warning: gradle-wrapper.jar not found at {}",
                "⚠".yellow(),
                android_dir.join(wrapper_jar).display()
            );
        }
    }

    let verbose = std::env::var("JFFI_VERBOSE").is_ok();

    let mut gradle_cmd = if cfg!(windows) {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "gradlew.bat"]);
        cmd
    } else {
        let mut cmd = Command::new("sh");
        cmd.arg("gradlew");
        cmd
    };
    gradle_cmd.current_dir(android_dir).env("JFFI_RUN", "1");
    crate::platform::configure_android_command(&mut gradle_cmd);
    if release {
        // Local release runs use the development key; distribution uses `bundle` profiles.
        let init_dir = std::env::current_dir()?.join("target/jffi/generated/android");
        std::fs::create_dir_all(&init_dir)?;
        let init_script = init_dir.join("run-release.gradle");
        std::fs::write(&init_script, "allprojects { p -> p.plugins.withId('com.android.application') { p.extensions.getByName('androidComponents').finalizeDsl { android -> android.buildTypes.getByName('release').signingConfig = android.signingConfigs.getByName('debug') } } }\n")?;
        gradle_cmd.arg("--init-script").arg(init_script);
        println!("  Local release run uses the Android development signing key; use jffi bundle for distribution.");
    }
    gradle_cmd.arg(if release {
        "assembleRelease"
    } else {
        "assembleDebug"
    });
    let build_result = if verbose {
        gradle_cmd.status().context("Failed to run Gradle build")?
    } else {
        let output = gradle_cmd.output().context("Failed to run Gradle build")?;
        if !output.status.success() {
            eprint!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        output.status
    };

    if !build_result.success() {
        anyhow::bail!("Gradle build failed. Check the error messages above.");
    }

    println!("  {} Installing APK to device...", "→".bright_blue());

    // Find the built APK
    let apk_path = android_dir.join(format!(
        "app/build/outputs/apk/{0}/app-{0}.apk",
        cargo_profile(release)
    ));

    if !apk_path.exists() {
        anyhow::bail!("APK not found at: {}", apk_path.display());
    }

    let package_name = apk_package(&apk_path)?;

    // Install APK using adb
    let mut install_cmd = Command::new(&adb_cmd);
    if let Some(ref s) = serial {
        install_cmd.args(["-s", s]);
    }
    install_cmd.args(["install", "-r", apk_path.to_str().unwrap()]);
    let install_output = install_cmd.output().context("Failed to install APK")?;

    if verbose {
        print!("{}", String::from_utf8_lossy(&install_output.stdout));
        eprint!("{}", String::from_utf8_lossy(&install_output.stderr));
    }

    if !install_output.status.success() {
        let stderr = String::from_utf8_lossy(&install_output.stderr);
        let stdout = String::from_utf8_lossy(&install_output.stdout);
        let details = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        anyhow::bail!("Failed to install APK on device: {details}");
    }

    println!("  {} Launching app...", "→".bright_blue());

    // The installed variant may have an applicationIdSuffix. Resolve its
    // launcher through Android rather than guessing a Kotlin class name.
    let adb = || {
        let mut cmd = Command::new(&adb_cmd);
        if let Some(ref s) = serial {
            cmd.args(["-s", s]);
        }
        cmd
    };
    let mut component = None;
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let result = adb()
            .args([
                "shell",
                "cmd",
                "package",
                "resolve-activity",
                "--brief",
                "-a",
                "android.intent.action.MAIN",
                "-c",
                "android.intent.category.LAUNCHER",
                "-p",
                &package_name,
            ])
            .output()?;
        if result.status.success() {
            if let Some(name) =
                launcher_component(&package_name, &String::from_utf8_lossy(&result.stdout))
            {
                component = Some(name.to_owned());
                break;
            }
        }
    }
    let component = component.with_context(|| format!("No launcher found for {package_name}"))?;
    let launch_status = adb()
        .args([
            "shell",
            "am",
            "start",
            "-W",
            "-n",
            &component.replace('$', "\\$"),
        ])
        .output()
        .context("Failed to launch app")?;
    let stdout = String::from_utf8_lossy(&launch_status.stdout);
    if !launch_status.status.success() || !stdout.lines().any(|line| line.trim() == "Status: ok") {
        anyhow::bail!(
            "Android activity launch failed: {stdout} {}",
            String::from_utf8_lossy(&launch_status.stderr)
        );
    }

    println!();
    println!("{}", "  ✅ App launched on device!".green());
    println!();

    Ok(())
}

fn macos_build_args(release: bool, ad_hoc: bool) -> Vec<&'static str> {
    let mut args = vec![
        "-configuration",
        native_configuration(release),
        "-derivedDataPath",
        "target/jffi/xcode/macos",
    ];
    // Projects may opt into local signing for run without changing archives.
    if release {
        args.push("JFFI_RUN_VARIANT=Local");
    }
    if ad_hoc && !release {
        args.extend(["CODE_SIGN_STYLE=Manual", "CODE_SIGN_IDENTITY=-"]);
    }
    args
}

fn run_macos(release: bool, ad_hoc: bool) -> Result<()> {
    use crate::platform::XcodeProject;

    println!("  {} Finding Xcode project...", "→".bright_blue());
    let project = XcodeProject::find(crate::platform::Platform::Macos)?;
    println!(
        "  {} Building and launching macOS app...",
        "→".bright_blue()
    );
    project.build("", &macos_build_args(release, ad_hoc))?;

    println!("  {} Launching app...", "→".bright_blue());
    let app_path = apple_app_path("macos", &project.scheme, release);

    checked_status(
        Command::new("xcrun")
            .args(["swift", "-e", include_str!("relaunch.swift")])
            .env(
                "JFFI_RUN_APP",
                app_path
                    .canonicalize()
                    .context("Missing built macOS application")?,
            ),
        "macOS app relaunch",
    )?;

    println!();
    println!("{}", "  ✅ macOS app launched!".green());

    Ok(())
}

const WINDOWS_LAUNCH_SCRIPT: &str = r#"
            $ErrorActionPreference = 'Stop'

            # Detect host architecture
            $arch = $env:PROCESSOR_ARCHITECTURE
            $platformDir = switch ($arch) {
                'AMD64' { 'x64' }
                'x86'   { 'x86' }
                'ARM64' { 'ARM64' }
                default { 'x64' }
            }

            Write-Host "Detected architecture: $arch → $platformDir"

            # Look for AppxManifest.xml in the matching platform directory
            $manifest = Get-Item -LiteralPath (Join-Path $env:JFFI_RUN_OUTPUT 'AppxManifest.xml')
            if (-not $manifest) { 
                throw "AppxManifest.xml not found for $platformDir. Build the project first with: jffi build --platform windows" 
            }

            Write-Host "Found manifest: $($manifest.FullName)"
            
            # Get the Package Name from the manifest
            $xml = [xml](Get-Content $manifest.FullName)
            $identity = $xml.Package.Identity.Name
            
            # Register/update in place. Uninstalling here would discard application data.
            Add-AppxPackage -Register $manifest.FullName -ForceApplicationShutdown -ForceUpdateFromAnyVersion

            # Get the Application ID from manifest
            $appId = $xml.Package.Applications.Application.Id
            
            # Get PackageFamilyName from the registered package (not from manifest GUID)
            $package = Get-AppxPackage -Name $identity
            if (-not $package) {
                throw "Package not found after registration. Identity: $identity"
            }
            
            $packageFamilyName = $package.PackageFamilyName
            $aumid = "$packageFamilyName!$appId"

            Write-Host "Package Family Name: $packageFamilyName"
            Write-Host "Launching: $aumid"
            Start-Process "shell:AppsFolder\$aumid"
            "#;

fn windows_host_platform() -> &'static str {
    match std::env::var("PROCESSOR_ARCHITECTURE").as_deref() {
        Ok("x86") => "x86",
        Ok("ARM64") => "ARM64",
        _ => "x64",
    }
}

fn launch_windows_app(release: bool) -> Result<()> {
    use std::process::{Command, Stdio};

    let windows_dir = std::env::current_dir()?.join("platforms/windows");
    let verbose = std::env::var("JFFI_VERBOSE").is_ok();

    // Deploy and launch the MSIX package via PowerShell
    // Detects host architecture and deploys only the matching build
    let mut ps_cmd = Command::new("powershell");
    ps_cmd
        .args([
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            WINDOWS_LAUNCH_SCRIPT,
        ])
        .current_dir(&windows_dir)
        .env(
            "JFFI_RUN_OUTPUT",
            std::env::current_dir()?.join(crate::platform::windows_output_dir(
                windows_host_platform(),
                release,
            )),
        );

    if !verbose {
        ps_cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }

    let status = ps_cmd.status()?;

    if !status.success() {
        anyhow::bail!("Failed to deploy/launch Windows app");
    }

    Ok(())
}

fn run_windows(release: bool) -> Result<()> {
    // Build project for host/active architecture (handles icons generation, uniffi cs, and msbuild)
    println!(
        "  {} Building Windows app (host architecture)...",
        "→".bright_blue()
    );
    // Already built with the requested configuration by run_project.

    println!();
    println!(
        "{}",
        "  🚀 Deploying and launching Windows app...".bright_cyan()
    );

    launch_windows_app(release)?;

    println!();
    println!("{}", "  ✅ App launched!".green());

    Ok(())
}

fn run_linux(release: bool) -> Result<()> {
    // run_project has already checked prerequisites and built the requested profile.
    // Copy the .so file to platforms/linux with the correct name
    let lib_path = std::fs::read_dir(format!("target/{}", cargo_profile(release)))
        .context("Failed to read target directory")?
        .filter_map(|e| e.ok())
        .find(|e| {
            let name = e.file_name();
            let name_str = name.to_string_lossy();
            name_str.starts_with("lib") && name_str.ends_with("core.so")
        })
        .map(|e| e.path())
        .context("Could not find core library (lib*core.so). Make sure to build first.")?;

    let lib_filename = lib_path
        .file_name()
        .context("Could not get library filename")?;
    let dest_path = format!("platforms/linux/{}", lib_filename.to_string_lossy());

    std::fs::copy(&lib_path, &dest_path).context("Failed to copy library to platforms/linux")?;

    // Check display environment for headless fallback
    let display_var = std::env::var("DISPLAY").unwrap_or_default();
    let wayland_var = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    let display_set = !display_var.trim().is_empty() || !wayland_var.trim().is_empty();

    let has_xvfb = Command::new("which")
        .arg("xvfb-run")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    // Allow user to disable headless mode via env var
    let force_no_headless = std::env::var("JFFI_HEADLESS")
        .map(|v| v == "0")
        .unwrap_or(false);

    if !display_set && !has_xvfb {
        anyhow::bail!(
            "No display server found. Either:\n\
             • SSH with X11 forwarding: ssh -X <host>\n\
             • Install xvfb: sudo apt install xvfb"
        );
    }

    // Launch the Python app
    println!("  {} Launching app...", "→".bright_blue());

    let mut cmd = if !display_set && !force_no_headless {
        println!(
            "  {} No display detected, using xvfb-run for headless mode...",
            "→".bright_blue()
        );
        println!("     (Set JFFI_HEADLESS=0 to disable this behavior)");
        let mut c = Command::new("xvfb-run");
        c.args([
            "--auto-servernum",
            "--server-args=-screen 0 1024x768x24",
            "python3",
            "main.py",
        ]);
        c
    } else {
        if !display_set && force_no_headless {
            println!(
                "  {} Headless mode disabled, attempting regular launch...",
                "→".bright_blue()
            );
        }
        let mut c = Command::new("python3");
        c.arg("main.py");
        c
    };

    let mut child = cmd
        .current_dir("platforms/linux")
        .env("GSK_RENDERER", "cairo")
        .env("GDK_DEBUG", "gl-disable")
        .env("NO_AT_BRIDGE", "1")
        .env("GTK_A11Y", "none")
        .env("LC_ALL", "C.UTF-8")
        .spawn()
        .context("Failed to launch app")?;

    let status = child.wait().context("App process error")?;

    if !status.success() {
        anyhow::bail!("App failed to run. If using remote X11, ensure XQuartz is running and SSH -X is enabled.");
    }

    println!("{}", "  ✅ App launched!".green());
    Ok(())
}

fn run_web() -> Result<()> {
    // Check if npm is installed
    let npm_check = Command::new("npm").arg("--version").output();

    if npm_check.is_err() || !npm_check.unwrap().status.success() {
        anyhow::bail!("npm is not installed. Please install Node.js and npm first.");
    }

    let config = crate::config::load_config()?;
    let web_config = config.platforms.web;
    let port = web_config.port;

    use std::process::Stdio;
    let verbose = std::env::var("JFFI_VERBOSE").is_ok();

    // Install npm dependencies if needed
    let node_modules = std::path::Path::new("platforms/web/node_modules");
    if !node_modules.exists() {
        println!("  {} Installing npm dependencies...", "→".bright_blue());
        let mut npm_cmd = Command::new("npm");
        npm_cmd.arg("install").current_dir("platforms/web");
        if !verbose {
            npm_cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
        let status = npm_cmd
            .status()
            .context("Failed to install npm dependencies")?;

        if !status.success() {
            anyhow::bail!("npm install failed");
        }
    }

    // Start Vite dev server
    let protocol = if web_config.https { "https" } else { "http" };
    let host_str = if web_config.host {
        "0.0.0.0"
    } else {
        "localhost"
    };

    println!("  {} Starting Vite dev server...", "→".bright_blue());
    println!(
        "  {} Server will open at {}://{}:{}",
        "→".bright_blue(),
        protocol,
        host_str,
        port
    );

    let mut vite_cmd = Command::new("npm");
    let mut args = vec![
        "run".to_string(),
        "dev".to_string(),
        "--".to_string(),
        "--port".to_string(),
        port.to_string(),
    ];

    if web_config.host {
        args.push("--host".to_string());
    }
    super::web_server::configure_https(&mut vite_cmd, &mut args, web_config.https)?;
    if web_config.open {
        args.push("--open".to_string());
    }
    if web_config.cors {
        args.push("--cors".to_string());
    }

    vite_cmd.args(&args).current_dir("platforms/web");
    if !verbose {
        vite_cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let status = vite_cmd
        .status()
        .context("Failed to start Vite dev server")?;

    if !status.success() {
        anyhow::bail!("Vite dev server failed");
    }

    println!("{}", "  ✅ Web server stopped".green());
    Ok(())
}

fn cargo_profile(release: bool) -> &'static str {
    if release {
        "release"
    } else {
        "debug"
    }
}

fn native_configuration(release: bool) -> &'static str {
    if release {
        "Release"
    } else {
        "Debug"
    }
}

fn apple_app_path(platform: &str, name: &str, release: bool) -> std::path::PathBuf {
    let configuration = native_configuration(release);
    let products = if platform == "ios" {
        format!("{}-iphonesimulator", configuration)
    } else {
        configuration.to_string()
    };
    std::path::PathBuf::from("target/jffi/xcode")
        .join(platform)
        .join("Build/Products")
        .join(products)
        .join(format!("{}.app", name))
}

fn checked_status(command: &mut Command, operation: &str) -> Result<()> {
    if !command
        .status()
        .with_context(|| format!("Failed to execute {}", operation))?
        .success()
    {
        anyhow::bail!("{} failed", operation);
    }
    Ok(())
}

fn select_android_avd<'a>(avds: &[&'a str], selector: Option<&str>) -> Result<&'a str> {
    match selector {
        Some(name) if name != "emulator" => avds.iter().copied().find(|avd| *avd == name)
            .with_context(|| format!("No Android AVD named '{name}'. Available AVDs: {}. Use --device-id for a connected device serial.", avds.join(", "))),
        _ => avds.first().copied().context("No Android AVDs available"),
    }
}

fn select_android_device(
    output: &str,
    physical: bool,
    requested: Option<&str>,
) -> Result<Option<String>> {
    let candidates: Vec<&str> = output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let id = fields.next()?;
            if fields.next()? != "device" {
                return None;
            }
            if let Some(requested) = requested {
                return (id == requested && (!physical || !id.starts_with("emulator-")))
                    .then_some(id);
            }
            (physical != id.starts_with("emulator-")).then_some(id)
        })
        .collect();
    if candidates.len() > 1 {
        anyhow::bail!(
            "Multiple Android devices match: {}. Pass --device-id",
            candidates.join(", ")
        );
    }
    Ok(candidates.first().map(|id| id.to_string()))
}

#[cfg(test)]
mod parity_tests {
    use super::*;

    #[test]
    fn custom_runner_is_platform_specific_and_distinct_from_build() {
        let path = std::env::temp_dir().join(format!("jffi-runner-{}.toml", std::process::id()));
        std::fs::write(&path, "[workspace.metadata.jffi.run]\nmacos=['bash','launch app.sh']\n[workspace.metadata.jffi.run-build]\nios=['build']").unwrap();
        assert!(project_command("run", &path, "ios", false)
            .unwrap()
            .is_none());
        let cmd = project_command("run", &path, "macos", true)
            .unwrap()
            .unwrap();
        assert_eq!(cmd.get_program(), "bash");
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            ["launch app.sh", "macos", "--release"]
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn run_build_is_opt_in_and_preserves_profile() {
        let dir = std::env::temp_dir().join(format!("jffi-run-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Cargo.toml");
        std::fs::write(&path, "[workspace.metadata.jffi.run-build]\nandroid=['python3','check build.py','build']\nmacos=['python3','check build.py','build']").unwrap();
        assert!(project_command("run-build", &path, "ios", false)
            .unwrap()
            .is_none());
        for (platform, release) in [("macos", false), ("android", true)] {
            let cmd = project_command("run-build", &path, platform, release)
                .unwrap()
                .unwrap();
            let mut expected = vec!["check build.py", "build", platform];
            if release {
                expected.push("--release");
            }
            assert_eq!(cmd.get_args().collect::<Vec<_>>(), expected);
        }
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn android_package_fallback_before_install() {
        let metadata = r#"{"applicationId":"example.app"}"#;
        for raw in [None, Some("broken"), Some("{}"), Some(metadata)] {
            assert_eq!(
                checked_package(raw, Some("example.app")).unwrap(),
                "example.app"
            );
        }
        assert_eq!(
            checked_package(Some(metadata), None).unwrap(),
            "example.app"
        );
        assert!(checked_package(None, None).is_err());
        assert!(checked_package(Some(metadata), Some("example.dev")).is_err());
        assert!(checked_package(None, Some("example..app")).is_err());
        let alias = "example.app/.Outer$Launcher";
        assert_eq!(launcher_component("example.app", alias), Some(alias));
    }

    #[test]
    fn android_run_uses_the_built_variant() {
        assert_eq!(
            launcher_component(
                "example.dev",
                "priority=0\r\nexample.dev/example.MainActivity\r\n"
            ),
            Some("example.dev/example.MainActivity")
        );
        assert!(launcher_component("example.dev", "example/.MainActivity").is_none());
        assert_eq!(
            android_application_id(r#"{"applicationId":"example.app.dev"}"#).unwrap(),
            "example.app.dev"
        );
        assert!(android_application_id("{}").is_err());
        assert!(android_application_id(r#"{"applicationId":" "}"#).is_err());
    }

    #[test]
    fn macos_signing_is_inherited_unless_explicitly_overridden_in_debug() {
        for args in [
            macos_build_args(false, false),
            macos_build_args(true, false),
            macos_build_args(true, true),
        ] {
            assert!(!args.iter().any(|arg| arg.starts_with("CODE_SIGN")));
        }
        assert!(macos_build_args(true, false).contains(&"JFFI_RUN_VARIANT=Local"));
        assert!(!macos_build_args(false, false).contains(&"JFFI_RUN_VARIANT=Local"));
        assert!(macos_build_args(false, true).contains(&"CODE_SIGN_IDENTITY=-"));
    }
    #[test]
    fn android_avd_selection_uses_exact_name_and_rejects_unknown_names() {
        let avds = ["Pixel_9", "Pixel_Tablet"];
        assert_eq!(
            select_android_avd(&avds, Some("Pixel_Tablet")).unwrap(),
            "Pixel_Tablet"
        );
        assert_eq!(
            select_android_avd(&avds, Some("emulator")).unwrap(),
            "Pixel_9"
        );
        assert!(select_android_avd(&avds, Some("missing")).is_err());
        assert!(select_android_avd(&[], None).is_err());
    }

    #[test]
    fn windows_registration_preserves_user_data_and_uses_the_selected_output() {
        assert!(!super::WINDOWS_LAUNCH_SCRIPT.contains("Remove-AppxPackage"));
        assert!(!super::WINDOWS_LAUNCH_SCRIPT.contains("Get-ChildItem"));
        assert!(super::WINDOWS_LAUNCH_SCRIPT.contains("$env:JFFI_RUN_OUTPUT"));
        assert!(super::WINDOWS_LAUNCH_SCRIPT.contains("-ForceUpdateFromAnyVersion"));
    }

    #[test]
    fn release_apple_paths_do_not_fall_back_to_debug() {
        assert_eq!(
            apple_app_path("ios", "Sample", true),
            std::path::PathBuf::from(
                "target/jffi/xcode/ios/Build/Products/Release-iphonesimulator/Sample.app"
            )
        );
        assert_eq!(
            apple_app_path("macos", "Sample", false),
            std::path::PathBuf::from("target/jffi/xcode/macos/Build/Products/Debug/Sample.app")
        );
    }
    #[test]
    fn android_selection_handles_physical_emulated_and_unauthorized_devices() {
        let devices = "List of devices attached\nemulator-5554\tdevice\nphone-1\tdevice\nphone-2\tunauthorized\n";
        assert_eq!(
            select_android_device(devices, true, None)
                .unwrap()
                .as_deref(),
            Some("phone-1")
        );
        assert_eq!(
            select_android_device(devices, false, None)
                .unwrap()
                .as_deref(),
            Some("emulator-5554")
        );
        assert_eq!(
            select_android_device(devices, false, Some("phone-1"))
                .unwrap()
                .as_deref(),
            Some("phone-1")
        );
        assert!(select_android_device(devices, true, Some("phone-2"))
            .unwrap()
            .is_none());
        assert!(select_android_device("one device\ntwo device", true, None).is_err());
    }
}
