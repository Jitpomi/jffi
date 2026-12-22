use clap::{Parser, Subcommand};
use std::path::PathBuf;

mod commands;
mod config;
mod platform;
mod setup;
mod templates;
mod templating;
mod web_bindings;

#[derive(Parser)]
#[command(name = "jffi")]
#[command(about = "JFFI - Cross-platform app framework with Rust + native UIs", long_about = None)]
#[command(version)]
struct Cli {
    /// Do not automatically install or reconcile managed build tools
    #[arg(long, global = true)]
    no_setup: bool,

    /// Disable network access and automatic tool setup
    #[arg(long, global = true)]
    offline: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create a new cross-platform app
    New {
        /// Project name
        name: String,

        /// Target platforms (comma-separated: ios,android,macos,windows,linux,web,multi)
        #[arg(short, long)]
        platforms: Option<String>,

        /// Project template (hello; todo and counter are coming soon)
        #[arg(short, long)]
        template: Option<String>,

        /// Project directory (defaults to current directory)
        #[arg(short = 'd', long)]
        path: Option<PathBuf>,

        /// Scaffold files without installing tools or running an initial build
        #[arg(long)]
        no_build: bool,
    },

    /// Build the app for specific platform(s)
    Build {
        /// Platform to build (ios, android, macos, windows, linux, web)
        #[arg(short, long)]
        platform: Option<String>,

        /// Build all enabled platforms
        #[arg(short, long)]
        all: bool,

        /// Release build
        #[arg(short, long)]
        release: bool,

        /// Prepare iOS libraries (the XCFramework includes device and simulator slices)
        #[arg(short, long)]
        device: bool,

        /// Build all configured Windows deployment architectures (Windows only)
        #[arg(long)]
        deploy: bool,

        /// Show verbose build output
        #[arg(short, long)]
        verbose: bool,

        /// Skip auto-generation of Android ndk-context JNI bridge
        #[arg(long)]
        no_android_bridge: bool,
    },

    /// Install missing tools and Rust targets for one platform
    Setup {
        /// Platform to prepare
        #[arg(short, long)]
        platform: String,
    },

    /// Run the app on specific platform
    Run {
        /// Platform to run on
        #[arg(short, long, default_value = "ios")]
        platform: String,

        /// iOS simulator family/name, Android AVD name/serial, or physical when omitted
        #[arg(short, long, num_args = 0..=1, default_missing_value = "physical")]
        device: Option<String>,

        /// Simulator UDID or connected device identifier (Android adb serial)
        #[arg(long)]
        device_id: Option<String>,

        /// Override project signing with ad-hoc signing for local macOS debug runs
        #[arg(long, conflicts_with = "release")]
        ad_hoc: bool,

        /// Show verbose build output
        #[arg(short, long)]
        verbose: bool,

        /// Skip auto-generation of Android ndk-context JNI bridge
        #[arg(long)]
        no_android_bridge: bool,

        /// Release build
        #[arg(short, long)]
        release: bool,
    },

    /// Build and run an app with debug diagnostics enabled
    Debug {
        /// Platform to debug
        #[arg(short, long, default_value = "ios")]
        platform: String,

        /// iOS simulator family/name, Android AVD name/serial, or physical when omitted
        #[arg(short, long, num_args = 0..=1, default_missing_value = "physical")]
        device: Option<String>,

        /// Simulator UDID or connected device identifier (Android adb serial)
        #[arg(long)]
        device_id: Option<String>,

        /// Skip auto-generation of Android ndk-context JNI bridge
        #[arg(long)]
        no_android_bridge: bool,
    },

    /// Watch mode - auto-rebuild on changes
    Dev {
        /// Platform to develop for
        #[arg(short, long, default_value = "ios")]
        platform: String,

        /// Show verbose build output
        #[arg(short, long)]
        verbose: bool,

        /// Skip auto-generation of Android ndk-context JNI bridge
        #[arg(long)]
        no_android_bridge: bool,
    },

    /// Add a new platform to existing project
    Add {
        /// Platform to add
        platform: String,
    },

    /// Remove a platform from existing project
    Remove {
        /// Platform to remove
        platform: String,
    },

    /// Bundle the app for distribution
    Bundle {
        /// Platform to bundle (ios, android, macos, windows, linux, web)
        #[arg(short, long)]
        platform: String,

        /// Output format (e.g. aab, apk, dmg, app, ipa, msix, flatpak)
        #[arg(short, long)]
        format: Option<String>,

        /// Signing profile to use (e.g. release, debug, ad_hoc, app_store)
        #[arg(long, default_value = "release")]
        profile: String,

        /// Disable code signing
        #[arg(long)]
        no_sign: bool,

        /// Enable notarization (macOS only)
        #[arg(long)]
        notarize: bool,

        /// Dry run: print what would be done without doing it
        #[arg(long)]
        dry_run: bool,

        /// Print the bundle plan
        #[arg(long)]
        print_plan: bool,

        /// Print exact native commands with secrets redacted
        #[arg(long)]
        print_commands: bool,
    },

    /// Diagnostics and health checks
    Doctor {
        /// Subsystem to check (config, bundle, or artifact)
        subcommand: Option<String>,

        /// APK/AAB to inspect for native payload and 16 KB compatibility
        #[arg(long, required_if_eq("subcommand", "artifact"))]
        artifact: Option<std::path::PathBuf>,

        /// Platform to check
        #[arg(short, long)]
        platform: Option<String>,

        /// Check for release readiness
        #[arg(long)]
        release: bool,

        /// Signing profile to validate for release readiness
        #[arg(long, default_value = "release")]
        profile: String,
    },

    /// Generate icons for all platforms
    Icons {
        /// Platform to generate icons for (or all)
        #[arg(short, long, default_value = "all")]
        platform: String,
    },

    /// Resize existing playstore-assets PNGs into Apple screenshot dimensions
    Screenshots,
}

fn main() -> anyhow::Result<()> {
    // Automatically unset CC_wasm32_unknown_unknown to prevent it from breaking the web build.
    // If it's in your shell profile, you can temporarily override it inline:
    // CC_wasm32_unknown_unknown=clang jffi dev --platform web
    std::env::remove_var("CC_wasm32_unknown_unknown");

    let cli = Cli::parse();

    if cli.no_setup || cli.offline {
        std::env::set_var("JFFI_NO_SETUP", "1");
    }
    if cli.offline {
        std::env::set_var("CARGO_NET_OFFLINE", "true");
    }

    match cli.command {
        Commands::New {
            name,
            platforms,
            template,
            path,
            no_build,
        } => {
            commands::new::create_project(
                &name,
                platforms.as_deref(),
                template.as_deref(),
                path,
                no_build,
            )?;
        }
        Commands::Build {
            platform,
            all,
            release,
            device,
            deploy,
            verbose,
            no_android_bridge,
        } => {
            if verbose {
                std::env::set_var("JFFI_VERBOSE", "1");
            }
            if no_android_bridge {
                std::env::set_var("JFFI_NO_ANDROID_BRIDGE", "1");
            }
            commands::build::build_project(platform, all, release, device, deploy)?;
        }
        Commands::Setup { platform } => {
            let platform = platform::Platform::from_str(&platform)
                .ok_or_else(|| anyhow::anyhow!("Unknown platform: {}", platform))?;
            setup::install_platform(&platform)?;
        }
        Commands::Run {
            platform,
            device,
            device_id,
            ad_hoc,
            verbose,
            no_android_bridge,
            release,
        } => {
            if verbose {
                std::env::set_var("JFFI_VERBOSE", "1");
            }
            if no_android_bridge {
                std::env::set_var("JFFI_NO_ANDROID_BRIDGE", "1");
            }
            commands::run::run_project(
                &platform,
                device.as_deref(),
                release,
                device_id.as_deref(),
                ad_hoc,
            )?;
        }
        Commands::Debug {
            platform,
            device,
            device_id,
            no_android_bridge,
        } => {
            std::env::set_var("JFFI_VERBOSE", "1");
            std::env::set_var("RUST_BACKTRACE", "1");
            println!("Debug diagnostics enabled. This command does not attach a debugger; use your native IDE for breakpoints.");
            if no_android_bridge {
                std::env::set_var("JFFI_NO_ANDROID_BRIDGE", "1");
            }
            commands::run::run_project(
                &platform,
                device.as_deref(),
                false,
                device_id.as_deref(),
                false,
            )?;
        }
        Commands::Dev {
            platform,
            verbose,
            no_android_bridge,
        } => {
            if verbose {
                std::env::set_var("JFFI_VERBOSE", "1");
            }
            if no_android_bridge {
                std::env::set_var("JFFI_NO_ANDROID_BRIDGE", "1");
            }
            commands::dev::watch_project(&platform)?;
        }
        Commands::Add { platform } => {
            commands::add::add_platform(&platform)?;
        }
        Commands::Remove { platform } => {
            commands::remove::remove_platform(&platform)?;
        }
        Commands::Bundle {
            platform,
            format,
            profile,
            no_sign,
            notarize,
            dry_run,
            print_plan,
            print_commands,
        } => {
            commands::bundle::bundle_project(commands::bundle::BundleOptions {
                platform: &platform,
                format: format.as_deref(),
                profile: &profile,
                no_sign,
                notarize,
                dry_run,
                print_plan,
                print_commands,
            })?;
        }
        Commands::Doctor {
            subcommand,
            artifact,
            platform,
            release,
            profile,
        } => {
            commands::doctor::run_doctor(
                subcommand.as_deref(),
                platform.as_deref(),
                release,
                &profile,
                artifact.as_deref(),
            )?;
        }
        Commands::Icons { platform } => {
            let config = crate::config::load_config()?;
            if platform == "all" {
                let platforms: Vec<&str> = config
                    .platforms
                    .enabled
                    .iter()
                    .map(String::as_str)
                    .collect();
                for p in platforms {
                    crate::commands::icons::generate_icons(&config, p)?;
                }
            } else {
                crate::commands::icons::generate_icons(&config, &platform)?;
            }
        }
        Commands::Screenshots => {
            crate::commands::screenshots::generate_screenshots()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod cli_tests {
    use super::{Cli, Commands};
    use clap::Parser;

    #[test]
    fn parses_native_development_commands() {
        assert!(matches!(
            Cli::try_parse_from(["jffi", "run", "--platform", "windows"])
                .unwrap()
                .command,
            Commands::Run { platform, .. } if platform == "windows"
        ));
        assert!(matches!(
            Cli::try_parse_from(["jffi", "debug", "--platform", "ios", "--device"])
                .unwrap()
                .command,
            Commands::Debug { platform, device: Some(value), .. } if platform == "ios" && value == "physical"
        ));
        assert!(matches!(
            Cli::try_parse_from(["jffi", "dev", "--platform", "linux"])
                .unwrap()
                .command,
            Commands::Dev { platform, .. } if platform == "linux"
        ));
    }

    #[test]
    fn parses_friendly_simulator_and_physical_device_selection() {
        for platform in ["ios", "android"] {
            assert!(matches!(
                Cli::try_parse_from(["jffi", "debug", "--platform", platform, "--device", "example"]).unwrap().command,
                Commands::Debug { device: Some(value), .. } if value == "example"
            ));
        }
        for selector in ["ipad", "iphone", "iPad Pro 11-inch (M4)"] {
            assert!(matches!(
                Cli::try_parse_from(["jffi", "run", "--platform", "ios", "--device", selector]).unwrap().command,
                Commands::Run { device: Some(value), .. } if value == selector
            ));
        }
        assert!(matches!(
            Cli::try_parse_from(["jffi", "run", "--device", "--device-id", "phone-id"]).unwrap().command,
            Commands::Run { device: Some(value), device_id: Some(id), .. } if value == "physical" && id == "phone-id"
        ));
    }

    #[test]
    fn parses_project_and_asset_commands() {
        assert!(matches!(
            Cli::try_parse_from(["jffi", "add", "web"]).unwrap().command,
            Commands::Add { platform } if platform == "web"
        ));
        assert!(matches!(
            Cli::try_parse_from(["jffi", "remove", "web"])
                .unwrap()
                .command,
            Commands::Remove { platform } if platform == "web"
        ));
        assert!(matches!(
            Cli::try_parse_from(["jffi", "icons", "--platform", "all"])
                .unwrap()
                .command,
            Commands::Icons { platform } if platform == "all"
        ));
        assert!(matches!(
            Cli::try_parse_from(["jffi", "screenshots"])
                .unwrap()
                .command,
            Commands::Screenshots
        ));
    }

    #[test]
    fn parses_read_only_bundle_preflight() {
        assert!(matches!(
            Cli::try_parse_from([
                "jffi",
                "bundle",
                "--platform",
                "ios",
                "--profile",
                "release",
                "--dry-run",
                "--print-commands"
            ])
            .unwrap()
            .command,
            Commands::Bundle {
                platform,
                profile,
                dry_run: true,
                print_commands: true,
                ..
            } if platform == "ios" && profile == "release"
        ));
    }
}
