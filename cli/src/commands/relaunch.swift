// Run via xcrun swift. Only request a normal quit of this exact build.
// The app's termination delegate may refuse or defer while jobs are active.
import AppKit
import Darwin

func fail(_ reason: String) -> Never {
    FileHandle.standardError.write(Data((reason + "\n").utf8))
    exit(1)
}

let url = URL(fileURLWithPath: ProcessInfo.processInfo.environment["JFFI_RUN_APP"]!).resolvingSymlinksInPath()
guard let bundle = Bundle(url: url), let exe = bundle.executableURL,
      let id = bundle.bundleIdentifier else { fail("Invalid application at \(url.path)") }

func matches(_ app: NSRunningApplication) -> Bool {
    app.bundleURL?.resolvingSymlinksInPath().path == url.path &&
    app.executableURL?.resolvingSymlinksInPath().path == exe.resolvingSymlinksInPath().path
}

let running = NSRunningApplication.runningApplications(withBundleIdentifier: id)
let previous = running.filter(matches)
guard previous.count <= 1 else { fail("Multiple instances of this build are running. Quit them before retrying.") }
if let old = previous.first {
    guard old.terminate() else { fail("Application declined to quit. Finish any active work and retry.") }
    let deadline = Date().addingTimeInterval(30)
    while !old.isTerminated && Date() < deadline {
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
    }
    if !old.isTerminated { fail("Previous instance is still running. No process was force-quit.") }
}
let config = NSWorkspace.OpenConfiguration()
config.createsNewApplicationInstance = true
NSWorkspace.shared.openApplication(at: url, configuration: config) { app, error in
    guard let app = app, matches(app), app.bundleIdentifier == id,
          !running.contains(where: { $0.processIdentifier == app.processIdentifier }) else {
        fail(error?.localizedDescription ?? "macOS did not launch a fresh instance of this build")
    }
    let deadline = Date().addingTimeInterval(30)
    func checkLaunch() {
        if app.isTerminated { fail("Application exited during launch") }
        if app.isFinishedLaunching {
            print("  Running \(url.path) (PID \(app.processIdentifier))")
            exit(0)
        }
        if Date() > deadline { fail("Application did not finish launching") }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { checkLaunch() }
    }
    checkLaunch()
}
RunLoop.main.run()
