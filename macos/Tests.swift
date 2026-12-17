import AppKit
import Darwin

private extension MacroStore {
    func waitForConfig() {
        let deadline = Date().addingTimeInterval(20)
        while configBusy && Date() < deadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
        precondition(!configBusy, "Configuration operation did not finish")
    }
    func loadAndWait() {
        load()
        waitForConfig()
    }
    func saveAndWait() -> Bool {
        var result: Bool?
        save { result = $0 }
        waitForConfig()
        return result!
    }
}

@main
struct ModelTests {
    static func main() throws {
        _ = NSApplication.shared
        precondition(ButtonNames.canonical(" 00 ") == "Left")
        precondition(ButtonNames.canonical("+1") == "Right")
        precondition(ButtonNames.canonical("003") == "3")
        var timing = RecordingTiming()
        precondition(timing.delay(code: 0, down: true, interval: 50, press: 30) == 0)
        precondition(timing.delay(code: 0, down: false, interval: 50, press: 30) == 30)
        precondition(timing.delay(code: 11, down: true, interval: 50, press: 30) == 50)
        precondition(timing.delay(code: 11, down: false, interval: 50, press: 30) == 30)
        var chord = RecordingTiming()
        precondition(chord.delay(code: 56, down: true, interval: 50, press: 30) == 0)
        precondition(chord.delay(code: 11, down: true, interval: 50, press: 30) == 0)
        precondition(chord.delay(code: 11, down: false, interval: 50, press: 30) == 30)
        precondition(chord.delay(code: 56, down: false, interval: 50, press: 30) == 0)
        var appended = RecordingTiming(hasEvents: true)
        precondition(appended.delay(code: 0, down: true, interval: 80, press: 45) == 80)
        precondition(appended.delay(code: 0, down: false, interval: 80, press: 45) == 45)
        let syntheticShift = RecordingModifiers.reconcile(.shift, held: [])
        precondition(syntheticShift.count == 1 && syntheticShift[0].0 == 56 && syntheticShift[0].1)
        precondition(RecordingModifiers.reconcile(.shift, held: [60]).isEmpty)
        let released = RecordingModifiers.reconcile([], held: [56, 60])
        precondition(released.count == 2 && released.allSatisfy { !$0.1 })
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("mousehelper-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let path = dir.appendingPathComponent("config.toml")
        let engine = URL(fileURLWithPath: CommandLine.arguments[1])
        let freshPath = dir.appendingPathComponent("fresh/config.toml")
        let fresh = MacroStore(configURL: freshPath, engineURL: engine)
        fresh.loadAndWait()
        precondition(fresh.loaded && fresh.error == nil && fresh.document.bindings.isEmpty)
        precondition(!FileManager.default.fileExists(atPath: freshPath.path))
        precondition(fresh.saveAndWait())
        fresh.loadAndWait()
        precondition(fresh.document.bindings.isEmpty)
        // Trying to enable an empty draft must not commit the deletion.
        fresh.addMacro(); fresh.addStep()
        precondition(fresh.sequencePeriodMS == 130)
        precondition(fresh.saveAndWait())
        let beforeDelete = try Data(contentsOf: freshPath)
        fresh.deleteMacro()
        fresh.togglePlayback()
        fresh.waitForConfig()
        let afterEnable = try Data(contentsOf: freshPath)
        precondition(afterEnable == beforeDelete && fresh.dirty && !fresh.running && fresh.error != nil)
        fresh.error = nil; fresh.loadAndWait()
        precondition(fresh.document.bindings.count == 1)
        fresh.edit { $0.keys = [MacroStep(key: "a", action: "down", waitMS: 0),
                                MacroStep(key: "a", action: "up", waitMS: 30)] }
        precondition(fresh.sequencePeriodMS == 130)
        fresh.edit { $0.intervalMS = 20 }
        precondition(fresh.sequencePeriodMS == 50)
        fresh.edit { $0.keys.append(MacroStep(key: "b", pressMS: 10, delayMS: 7)) }
        precondition(fresh.sequencePeriodMS == 47)
        fresh.edit { $0.keys = [MacroStep(key: "a", pressMS: 0, delayMS: 0)] }
        precondition(fresh.sequencePeriodMS == 1)
        fresh.deleteMacro()
        precondition(fresh.sequencePeriodMS == 0 && fresh.saveAndWait())
        fresh.loadAndWait()
        precondition(fresh.document.bindings.isEmpty)
        // JSON fits the helper's input limit, but expanded TOML cannot be reopened.
        let original = try Data(contentsOf: freshPath)
        fresh.addMacro()
        let pair = [MacroStep(key: "a", action: "down"), MacroStep(key: "a", action: "up")]
        fresh.edit { $0.keys = Array(repeating: pair, count: 40_000).flatMap { $0 } }
        let json = try JSONEncoder().encode(fresh.document)
        precondition(json.count < 4 * 1024 * 1024)
        precondition(!fresh.saveAndWait() && fresh.dirty && fresh.error?.contains("4 MiB") == true)
        let afterOversize = try Data(contentsOf: freshPath)
        precondition(afterOversize == original)
        // Unsupported formats must fail without changing the file.
        for unsupported in ["mouse_button='Left'\nkeys=['a']", "[[bindings]]\nmouse_button='Left'\nkeys=['a']"] {
            let unsupportedPath = dir.appendingPathComponent("unsupported.toml")
            try unsupported.write(to: unsupportedPath, atomically: true, encoding: .utf8)
            let rejected = MacroStore(configURL: unsupportedPath, engineURL: engine)
            rejected.loadAndWait()
            precondition(!rejected.loaded && rejected.error != nil && !rejected.saveAndWait())
            let preservedUnsupported = try String(contentsOf: unsupportedPath, encoding: .utf8)
            precondition(preservedUnsupported == unsupported)
        }
        let current = """
        interval_ms = 79
        press_duration_ms = 31
        [[bindings]]
        mouse_button = "Left"
        keys = [{ key = "a" }, { key = "b", press_ms = 42, delay_ms = 91 }]
        [[bindings]]
        mouse_button = "Right"
        interval_ms = 27
        press_duration_ms = 14
        keys = [{ key = "c" }]
        """
        try current.write(to: path, atomically: true, encoding: .utf8)
        let store = MacroStore(configURL: path, engineURL: engine)
        store.loadAndWait()
        precondition(store.loaded && store.error == nil)
        precondition(store.document.bindings.count == 2)
        precondition(store.document.bindings[0].keys[1].pressMS == 42)
        precondition(store.document.bindings[1].pressDurationMS == 14)
        precondition(store.document.intervalMS == 79)
        precondition(store.document.bindings.allSatisfy { $0.mode == .hold })
        store.edit { $0.name = "连招 \"A\"\n测试"; $0.mode = .toggle }
        precondition(store.saveAndWait())
        store.loadAndWait()
        precondition(store.selected?.name == "连招 \"A\"\n测试")
        precondition(store.selected?.mode == .toggle && store.document.bindings[1].mode == .hold)
        precondition(store.selected?.keys[0].pressMS == nil)
        precondition(store.selected?.keys[1].delayMS == 91)
        store.assign("Right")
        precondition(store.selected?.mouseButton == "Left" && store.error != nil)
        store.error = nil
        store.addMacro()
        precondition(store.selected?.mouseButton == "3")
        precondition(store.selected?.mode == .hold)
        precondition(!store.saveAndWait()) // Empty drafts cannot overwrite saved macros.
        store.error = nil
        store.edit { macro in
            macro.name = "组合键"
            macro.keys = [MacroStep(key: "cmd", action: "down", waitMS: 0), MacroStep(key: "a", action: "down", waitMS: 12), MacroStep(key: "a", action: "up", waitMS: 36), MacroStep(key: "cmd", action: "up", waitMS: 0)]
        }
        let id = store.selectedID!
        precondition(store.saveAndWait())
        let good = try String(contentsOf: path, encoding: .utf8)
        store.removeStep(store.selected!.keys[0].id)
        precondition(!store.saveAndWait())
        let preserved = try String(contentsOf: path, encoding: .utf8)
        precondition(preserved == good)
        store.error = nil; store.loadAndWait()
        let restored = store.document.bindings.last!
        precondition(restored.keys.count == 4 && restored.keys[2].waitMS == 36)
        precondition(restored.id != id) // Transient UI identities never leak to disk.
        store.choose(restored.id)
        store.edit { $0.name = "外部修改检测" }
        try (good + "\n# external edit\n").write(to: path, atomically: true, encoding: .utf8)
        precondition(!store.saveAndWait())
        precondition(store.dirty)
        let external = try String(contentsOf: path, encoding: .utf8)
        precondition(external == good + "\n# external edit\n")
        // Every key offered in the visual menu must be accepted by the backend.
        let catalog = MacroStore(configURL: dir.appendingPathComponent("catalog.toml"), engineURL: engine)
        catalog.loadAndWait(); catalog.addMacro()
        catalog.edit { $0.keys = KeyNames.catalog.map { MacroStep(key: $0.key) } }
        precondition(catalog.saveAndWait())
        // Edits after a save starts must stay dirty and cannot leak into the snapshot.
        catalog.edit { $0.name = "snapshot" }
        var savedCurrent: Bool?
        catalog.save { savedCurrent = $0 }
        precondition(catalog.configBusy)
        var canQuit: Bool?
        catalog.quitAfterConfig { canQuit = $0 }
        catalog.edit { $0.name = "new edit" }
        catalog.waitForConfig()
        precondition(canQuit == false && savedCurrent == false && catalog.dirty && catalog.selected?.name == "new edit")
        let snapshot = try String(contentsOf: catalog.configURL, encoding: .utf8)
        precondition(snapshot.contains("snapshot") && !snapshot.contains("new edit"))
        precondition(catalog.saveAndWait())
        catalog.load()
        catalog.edit { $0.name = "edited during reload" }
        catalog.waitForConfig()
        precondition(catalog.dirty && catalog.selected?.name == "edited during reload")
        // Independent repeats work without a sequence and survive the Rust/TOML bridge.
        store.error = nil; store.loadAndWait(); store.addMacro()
        store.addRepeatKey(); store.addRepeatKey()
        store.edit { $0.mode = .toggle }
        precondition(store.selected!.keys.isEmpty)
        precondition(store.selected!.repeatKeys.map { $0.key } == ["r", "t"])
        precondition(store.selected!.repeatKeys.map { $0.intervalMS } == [4000, 10000])
        store.updateRepeatKey(store.selected!.repeatKeys[0].id) { $0.pressMS = 45 }
        precondition(store.saveAndWait())
        store.loadAndWait()
        let repeats = store.document.bindings.last!
        precondition(repeats.keys.isEmpty && repeats.repeatKeys.count == 2)
        precondition(repeats.mode == .toggle)
        precondition(repeats.repeatKeys[0].pressMS == 45 && repeats.repeatKeys[1].intervalMS == 10000)
        store.choose(repeats.id)
        let repeatGood = try String(contentsOf: path, encoding: .utf8)
        store.updateRepeatKey(repeats.repeatKeys[1].id) { $0.key = "r" }
        precondition(!store.saveAndWait())
        let afterDuplicateRepeat = try String(contentsOf: path, encoding: .utf8)
        precondition(afterDuplicateRepeat == repeatGood)
        store.error = nil; store.loadAndWait(); store.choose(store.document.bindings.last!.id)
        store.updateRepeatKey(store.selected!.repeatKeys[0].id) { $0.intervalMS = 0 }
        precondition(!store.saveAndWait())
        let afterInvalidRepeat = try String(contentsOf: path, encoding: .utf8)
        precondition(afterInvalidRepeat == repeatGood)
        store.error = nil; store.loadAndWait(); store.choose(store.document.bindings.last!.id)
        store.edit { $0.repeatKeys = [MacroRepeatKey(key: "R", intervalMS: 4000), MacroRepeatKey(key: "keycode:17", intervalMS: 10000)] }
        store.addRepeatKey()
        precondition(store.selected!.repeatKeys.last!.key == "a")
        precondition(store.saveAndWait())
        // Suspend the conversion process itself so both timeouts are deterministic.
        let suspended = dir.appendingPathComponent("suspended-converter.sh")
        try "#!/bin/sh\nkill -STOP $$\nexit 1\n".write(to: suspended, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: suspended.path)
        let stalledPath = dir.appendingPathComponent("stalled.toml")
        let stalled = MacroStore(configURL: stalledPath, engineURL: suspended, conversionTimeout: 0.5)
        stalled.loadAndWait(); stalled.addMacro(); stalled.addStep()
        stalled.save()
        precondition(stalled.configBusy && stalled.error == nil)
        stalled.waitForConfig()
        precondition(stalled.dirty && stalled.error?.contains("超时") == true)
        precondition(!FileManager.default.fileExists(atPath: stalledPath.path))
        try current.write(to: stalledPath, atomically: true, encoding: .utf8)
        stalled.error = nil
        stalled.load()
        precondition(stalled.configBusy && stalled.error == nil)
        stalled.waitForConfig()
        precondition(stalled.error?.contains("超时") == true && stalled.dirty)
        let unchanged = try String(contentsOf: stalledPath, encoding: .utf8)
        precondition(unchanged == current)
        // A suspended playback process must not block stopping or the UI thread.
        let stub = dir.appendingPathComponent("playback-stub.sh")
        let pidFile = dir.appendingPathComponent("playback.pid")
        let quote: (String) -> String = { "'" + $0.replacingOccurrences(of: "'", with: "'\\''") + "'" }
        let script = """
        #!/bin/sh
        if [ "$1" = "--play" ]; then
            echo $$ > \(quote(pidFile.path))
            exec /bin/sleep 60
        fi
        exec \(quote(engine.path)) "$@"
        """
        try script.write(to: stub, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: stub.path)
        let lifecyclePath = dir.appendingPathComponent("lifecycle.toml")
        try current.write(to: lifecyclePath, atomically: true, encoding: .utf8)
        let lifecycle = MacroStore(configURL: lifecyclePath, engineURL: stub)
        lifecycle.loadAndWait()
        lifecycle.togglePlayback()
        lifecycle.quitAfterConfig { canQuit = $0 }
        lifecycle.waitForConfig()
        precondition(canQuit == true && !lifecycle.running && !FileManager.default.fileExists(atPath: pidFile.path))
        lifecycle.togglePlayback()
        let launchDeadline = Date().addingTimeInterval(3)
        while !FileManager.default.fileExists(atPath: pidFile.path) && Date() < launchDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        let pid = Int32(try String(contentsOf: pidFile, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines))!
        precondition(lifecycle.running && Darwin.kill(pid, SIGSTOP) == 0)
        var stopped = false
        let stopStart = Date()
        lifecycle.startRecording()
        // Switching windows cancels a recording that is waiting for playback to stop.
        lifecycle.finishCapture()
        lifecycle.stopPlayback { stopped = true }
        precondition(Date().timeIntervalSince(stopStart) < 0.5 && lifecycle.stopping)
        let stopDeadline = Date().addingTimeInterval(5)
        while !stopped && Date() < stopDeadline {
            RunLoop.main.run(until: Date().addingTimeInterval(0.02))
        }
        if !stopped { _ = Darwin.kill(pid, SIGCONT); _ = Darwin.kill(pid, SIGTERM) }
        precondition(stopped && !lifecycle.running && !lifecycle.stopping && !lifecycle.recording)
        print("macOS model checks passed: current configuration, empty setup, legacy rejection, timings, names, assignments, recording roundtrip, independent repeats, invalid-event protection, conflict protection, key catalog, nonblocking stop, empty activation, sequence periods, configuration snapshots and timeouts.")
    }
}
