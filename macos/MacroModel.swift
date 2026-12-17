import AppKit
import ApplicationServices
import Darwin
import SwiftUI

struct MacroStep: Identifiable, Codable {
    var id = UUID()
    var key: String
    var action: String? = nil
    var pressMS: Int? = nil
    var delayMS: Int? = nil
    var waitMS: Int? = nil
    enum CodingKeys: String, CodingKey { case key, action; case pressMS = "press_ms", delayMS = "delay_ms", waitMS = "wait_ms" }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(key, forKey: .key)
        if let action = action {
            try c.encode(action, forKey: .action); try c.encode(waitMS ?? 0, forKey: .waitMS)
        } else {
            try c.encodeIfPresent(pressMS, forKey: .pressMS); try c.encodeIfPresent(delayMS, forKey: .delayMS)
        }
    }
}
struct MacroRepeatKey: Identifiable, Codable {
    var id = UUID()
    var key: String
    var intervalMS: Int
    var pressMS: Int? = nil
    enum CodingKeys: String, CodingKey { case key; case intervalMS = "interval_ms", pressMS = "press_ms" }
}
enum MacroExecutionMode: String, Codable, CaseIterable {
    case hold, toggle
    var title: String { self == .hold ? "按住执行" : "按下切换" }
    var detail: String {
        self == .hold ? "按住鼠标按钮时执行，松开立即停止。" : "按一下开始，再按一下停止；松开按钮后继续执行。"
    }
}
struct MacroBinding: Identifiable, Codable {
    var id = UUID()
    var name: String? = nil
    var mouseButton: String
    var mode: MacroExecutionMode = .hold
    var keys: [MacroStep]
    var repeatKeys: [MacroRepeatKey] = []
    var intervalMS: Int? = nil
    var pressDurationMS: Int? = nil
    enum CodingKeys: String, CodingKey { case name, keys, mode; case repeatKeys = "repeat_keys", mouseButton = "mouse_button", intervalMS = "interval_ms", pressDurationMS = "press_duration_ms" }
    var title: String { name?.isEmpty == false ? name! : "\(ButtonNames.title(mouseButton))宏" }
    // UUIDs are view identity only and never enter the stored configuration.
    init(name: String?, mouseButton: String, keys: [MacroStep], intervalMS: Int? = nil, pressDurationMS: Int? = nil, repeatKeys: [MacroRepeatKey] = [], mode: MacroExecutionMode = .hold) {
        self.name = name; self.mouseButton = mouseButton; self.keys = keys; self.intervalMS = intervalMS; self.pressDurationMS = pressDurationMS
        self.repeatKeys = repeatKeys
        self.mode = mode
    }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decodeIfPresent(String.self, forKey: .name)
        mouseButton = ButtonNames.canonical(try c.decode(String.self, forKey: .mouseButton))
        mode = try c.decodeIfPresent(MacroExecutionMode.self, forKey: .mode) ?? .hold
        keys = try c.decodeIfPresent([MacroStep].self, forKey: .keys) ?? []
        repeatKeys = try c.decodeIfPresent([MacroRepeatKey].self, forKey: .repeatKeys) ?? []
        intervalMS = try c.decodeIfPresent(Int.self, forKey: .intervalMS)
        pressDurationMS = try c.decodeIfPresent(Int.self, forKey: .pressDurationMS)
    }
}
struct MacroDocument: Codable {
    var intervalMS = 100
    var pressDurationMS = 30
    var bindings: [MacroBinding] = []
    enum CodingKeys: String, CodingKey { case bindings; case intervalMS = "interval_ms", pressDurationMS = "press_duration_ms" }
}
enum ButtonNames {
    static func canonical(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalized = UInt8(trimmed).map(String.init) ?? trimmed
        switch normalized.lowercased() {
        case "left", "0": return "Left"
        case "right", "1": return "Right"
        case "middle", "2": return "Middle"
        default: return normalized
        }
    }
    static func title(_ raw: String) -> String {
        switch canonical(raw) {
        case "Left": return "左键"
        case "Right": return "右键"
        case "Middle": return "滚轮中键"
        case "3": return "侧键 1"
        case "4": return "侧键 2"
        default: return "鼠标按钮 \(raw)"
        }
    }
    static func fromEvent(_ number: Int) -> String { canonical(String(number)) }
}

// Some event sources include aggregate modifier flags on key events without
// separate flagsChanged notifications. Preserve those chords as well.
enum RecordingModifiers {
    static let groups: [(UInt16, UInt16, NSEvent.ModifierFlags)] = [(56, 60, .shift), (59, 62, .control), (58, 61, .option), (55, 54, .command), (63, 63, .function)]
    static func reconcile(_ flags: NSEvent.ModifierFlags, held: Set<UInt16>) -> [(UInt16, Bool)] {
        var events: [(UInt16, Bool)] = []
        for (left, right, mask) in groups {
            let pressed = held.intersection([left, right])
            if flags.contains(mask) && pressed.isEmpty { events.append((left, true)) }
            if !flags.contains(mask) { events += pressed.sorted().map { ($0, false) } }
        }
        return events
    }
}

/// Fixed-time recording keeps chord order and overlap while removing human pauses.
struct RecordingTiming {
    var elapsed = 0
    var pressedAt: [UInt16: Int] = [:]
    var hasEvents = false
    mutating func delay(code: UInt16, down: Bool, interval: Int, press: Int) -> Int {
        let wait: Int
        if down {
            wait = hasEvents && pressedAt.isEmpty ? interval : 0
            elapsed += wait
            pressedAt[code] = elapsed
        } else {
            wait = max(0, (pressedAt.removeValue(forKey: code) ?? elapsed) + press - elapsed)
            elapsed += wait
        }
        hasEvents = true
        return wait
    }
}

struct PermissionStatus: Decodable {
    let keyboard: Bool
    let input_monitoring: Bool
}

final class MacroStore: ObservableObject {
    @Published var showPermissions = false
    @Published var permissionStatus: PermissionStatus?
    @Published var permissionBusy = false
    @Published var permissionMessage = ""
    @Published var document = MacroDocument() {
        didSet { revision &+= 1 }
    }
    private var revision: UInt64 = 0
    @Published private(set) var configBusy = false
    private var pendingQuit: (() -> Void)?
    @Published var selectedID: UUID?
    @Published var dirty = false
    @Published var loaded = false
    @Published var running = false
    @Published var stopping = false
    @Published var recording = false
    @Published var useActualRecordingTime = false
    @Published var recordingIntervalMS = UserDefaults.standard.object(forKey: "recordingIntervalMS") as? Int ?? 50 {
        didSet { UserDefaults.standard.set(recordingIntervalMS, forKey: "recordingIntervalMS") }
    }
    @Published var recordingPressMS = UserDefaults.standard.object(forKey: "recordingPressMS") as? Int ?? 30 {
        didSet { UserDefaults.standard.set(recordingPressMS, forKey: "recordingPressMS") }
    }
    private var recordingTiming = RecordingTiming()
    @Published var detecting = false
    @Published var message = "正在读取设置…"
    @Published var error: String?
    private var loadedText: String?
    private var process: Process?
    private var control: Pipe?
    private var stopCompletions: [() -> Void] = []
    private var monitor: Any?
    private var held = Set<UInt16>()
    private var lastTime: TimeInterval = 0
    private var recordingCount = 0
    private var recordingBinding: UUID?
    private var captureRequest = UUID()
    let configURL: URL
    let engineURL: URL
    private let conversionTimeout: TimeInterval
    init(configURL: URL = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".config/mousehelper/config.toml"), engineURL: URL = Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/mouseHelper-engine"), conversionTimeout: TimeInterval = 15) {
        self.configURL = configURL; self.engineURL = engineURL
        self.conversionTimeout = conversionTimeout
    }
    var selected: MacroBinding? { document.bindings.first { $0.id == selectedID } }
    var controlsLocked: Bool { recording || detecting || stopping || configBusy }
    var sequencePeriodMS: Int {
        guard let macro = selected, !macro.keys.isEmpty else { return 0 }
        let gap = macro.intervalMS ?? document.intervalMS
        let press = macro.pressDurationMS ?? document.pressDurationMS
        var duration = 0
        for step in macro.keys {
            if step.action == nil {
                duration += (step.pressMS ?? press) + (step.delayMS ?? gap)
            } else {
                duration += step.waitMS ?? 0
            }
        }
        // Match Config::resolve: a tap already includes its trailing delay.
        if macro.keys.last?.action != nil { duration += gap }
        return max(1, duration)
    }
    func edit(_ body: (inout MacroBinding) -> Void) {
        guard let index = document.bindings.firstIndex(where: { $0.id == selectedID }) else { return }
        body(&document.bindings[index]); changed()
    }
    private func changed() { dirty = true; NSApp.mainWindow?.isDocumentEdited = true }
    func choose(_ id: UUID) { finishCapture(); selectedID = id }
    func addMacro() {
        finishCapture()
        let used = Set(document.bindings.map { ButtonNames.canonical($0.mouseButton) })
        guard let button = (["3", "4", "Middle", "Right", "Left"] + (5...255).map(String.init)).first(where: { !used.contains($0) }) else { error = "所有鼠标按钮均已有绑定。"; return }
        let macro = MacroBinding(name: "新建宏 \(document.bindings.count + 1)", mouseButton: button, keys: [])
        document.bindings.append(macro); selectedID = macro.id; changed()
        message = "录制按键，或手动添加一个按键。"
    }
    func deleteMacro() {
        finishCapture(); document.bindings.removeAll { $0.id == selectedID }; selectedID = document.bindings.first?.id; changed()
    }
    func assign(_ button: String) {
        let canonical = ButtonNames.canonical(button)
        guard let number = Int(canonical) ?? ["Left": 0, "Right": 1, "Middle": 2][canonical], (0...255).contains(number) else { return }
        if let other = document.bindings.first(where: { $0.id != selectedID && ButtonNames.canonical($0.mouseButton) == canonical }) {
            error = "\(ButtonNames.title(canonical))已绑定“\(other.title)”。请先修改该宏的触发按钮。"; return
        }
        edit { $0.mouseButton = canonical }; message = "已绑定到\(ButtonNames.title(canonical))。"
    }
    func addStep() { edit { $0.keys.append(MacroStep(key: "a")) } }
    func updateStep(_ id: UUID, _ body: (inout MacroStep) -> Void) {
        edit { macro in if let i = macro.keys.firstIndex(where: { $0.id == id }) { body(&macro.keys[i]) } }
    }
    func moveStep(_ id: UUID, by delta: Int) {
        edit { macro in
            guard let i = macro.keys.firstIndex(where: { $0.id == id }), macro.keys.indices.contains(i + delta) else { return }
            macro.keys.swapAt(i, i + delta)
        }
    }
    func removeStep(_ id: UUID) { edit { $0.keys.removeAll { $0.id == id } } }
    func addRepeatKey() {
        edit { macro in
            let used = Set(macro.repeatKeys.map { KeyNames.canonical($0.key) })
            guard let key = (["r", "t"] + KeyNames.catalog.map { $0.key }).first(where: { !used.contains(KeyNames.canonical($0)) }) else { return }
            macro.repeatKeys.append(MacroRepeatKey(key: key, intervalMS: key == "t" ? 10000 : 4000))
        }
    }
    func updateRepeatKey(_ id: UUID, _ body: (inout MacroRepeatKey) -> Void) {
        edit { macro in if let i = macro.repeatKeys.firstIndex(where: { $0.id == id }) { body(&macro.repeatKeys[i]) } }
    }
    func removeRepeatKey(_ id: UUID) { edit { $0.repeatKeys.removeAll { $0.id == id } } }
    private func checkSize(_ data: Data) throws {
        guard data.count <= 4 * 1024 * 1024 else { throw failure("宏内容超过 4 MiB，请减少按键事件。") }
    }
    private func backend(_ arguments: [String], input: Data? = nil) throws -> Data {
        if let input = input { try checkSize(input) }
        // Files avoid pipe deadlocks when a large recording is being converted.
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let inURL = dir.appendingPathComponent("input"), outURL = dir.appendingPathComponent("output"), errURL = dir.appendingPathComponent("error")
        try (input ?? Data()).write(to: inURL); try Data().write(to: outURL); try Data().write(to: errURL)
        let stdin = try FileHandle(forReadingFrom: inURL), stdout = try FileHandle(forWritingTo: outURL), stderr = try FileHandle(forWritingTo: errURL)
        defer { try? stdin.close(); try? stdout.close(); try? stderr.close() }
        let p = Process(); p.executableURL = engineURL; p.arguments = arguments
        p.standardInput = stdin; p.standardOutput = stdout; p.standardError = stderr
        let finished = DispatchSemaphore(value: 0)
        p.terminationHandler = { _ in finished.signal() }
        try p.run()
        // System permission requests may wait for the user. Only bound conversions.
        let converting = arguments.first == "--ui-encode" || arguments.first == "--ui-decode"
        if finished.wait(timeout: converting ? .now() + conversionTimeout : .distantFuture) == .timedOut {
            // Conversion helpers never own playback keys and may be suspended.
            if p.isRunning { _ = Darwin.kill(p.processIdentifier, SIGKILL) }
            throw failure("设置转换超时，原文件未更改。请重试。")
        }
        if p.terminationStatus != 0 {
            let diagnostic = String(decoding: try Data(contentsOf: errURL), as: UTF8.self)
            throw failure(friendly(diagnostic))
        }
        return try Data(contentsOf: outURL)
    }
    private func failure(_ message: String) -> NSError { NSError(domain: "mouseHelper", code: 1, userInfo: [NSLocalizedDescriptionKey: message]) }
    private func friendly(_ diagnostic: String) -> String {
        if diagnostic.contains("Duplicate mouse") { return "一个鼠标按钮只能绑定一个宏，请选择其他按钮。" }
        if diagnostic.contains("Duplicate repeat") { return "同一个宏中，每个独立循环按键只能添加一次。" }
        if diagnostic.contains("without a release") || diagnostic.contains("without down") || diagnostic.contains("Repeated key down") || diagnostic.contains("already held") { return "按下和松开事件没有正确配对，请检查顺序或重新录制。" }
        if diagnostic.contains("Unknown key") || diagnostic.contains("Unknown repeat key") { return "存在无法识别的按键，请重新选择按键。" }
        if diagnostic.contains("Repeat interval") || diagnostic.contains("Repeat key") { return "循环周期须在 1–600000 ms 之间，按住时长不能超过循环周期。" }
        if diagnostic.contains("Timing") { return "延时必须在 0–600000 毫秒之间。" }
        if diagnostic.contains("has no keys") { return "宏中还没有按键，请录制或添加按键后保存。" }
        return "无法读取或保存宏设置。请检查现有设置是否有效，以及应用是否有文件访问权限。"
    }
    private func diskText() throws -> String? {
        guard FileManager.default.fileExists(atPath: configURL.path) else { return nil }
        return try String(contentsOf: configURL, encoding: .utf8)
    }
    private func performConfigIO<T>(_ work: @escaping () throws -> T,
                                    completion: @escaping (Result<T, Error>) -> Void) {
        configBusy = true
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try work() }
            DispatchQueue.main.async {
                self.configBusy = false
                completion(result)
                let finished = self.pendingQuit
                self.pendingQuit = nil
                finished?()
            }
        }
    }
    func load() {
        guard !configBusy else { return }
        finishCapture()
        let requestedRevision = revision
        message = "正在读取设置…"
        performConfigIO({ [self] () throws -> (String?, MacroDocument) in
            guard let disk = try diskText() else { return (nil, MacroDocument()) }
            let data = try backend(["--ui-decode"], input: Data(disk.utf8))
            return (disk, try JSONDecoder().decode(MacroDocument.self, from: data))
        }) { [self] result in
            guard revision == requestedRevision else {
                message = "读取期间有新编辑，已保留当前内容。"
                return
            }
            switch result {
            case .success(let (disk, decoded)):
                document = decoded; selectedID = decoded.bindings.first?.id; loadedText = disk
                loaded = true; dirty = false; NSApp.mainWindow?.isDocumentEdited = false
                message = "选择一个宏，设置触发按钮和按键序列。"
            case .failure(let reason):
                message = "读取失败。"; error = reason.localizedDescription
            }
        }
    }
    func save(completion: @escaping (Bool) -> Void = { _ in }) {
        guard !configBusy else { completion(false); return }
        finishCapture()
        guard loaded else {
            error = "设置尚未成功读取，请重新加载后再试。"
            completion(false); return
        }
        if let empty = document.bindings.first(where: { $0.keys.isEmpty && $0.repeatKeys.isEmpty }) {
            selectedID = empty.id; error = "“\(empty.title)”还没有按键，请录制或添加循环按键。"
            completion(false); return
        }
        let snapshot = document, savedRevision = revision, expectedText = loadedText
        message = "正在保存设置…"
        performConfigIO({ [self] in
            let encoded = try backend(["--ui-encode"], input: JSONEncoder().encode(snapshot))
            // Pretty-printed TOML can exceed the input limit even when JSON fits.
            try checkSize(encoded)
            guard try diskText() == expectedText else {
                throw failure("设置已被其他程序修改。当前编辑仍保留，请重新加载最新设置后再编辑。")
            }
            try FileManager.default.createDirectory(at: configURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try encoded.write(to: configURL, options: .atomic)
            return String(decoding: encoded, as: UTF8.self)
        }) { [self] result in
            switch result {
            case .success(let text):
                loadedText = text
                guard savedRevision == revision else {
                    changed()
                    message = "已保存之前的版本。新修改仍未保存。"
                    completion(false); return
                }
                dirty = false; NSApp.mainWindow?.isDocumentEdited = false
                message = running ? "已保存。停止后重新启用，以应用修改。" : "所有宏已保存。"
                completion(true)
            case .failure(let reason):
                message = "保存失败。"; error = reason.localizedDescription
                completion(false)
            }
        }
    }
    func openPermissions() {
        finishCapture()
        showPermissions = true
        refreshPermissions()
    }
    func refreshPermissions(request: String? = nil) {
        guard !permissionBusy else { return }
        permissionBusy = true
        permissionMessage = request == nil ? "正在检测播放进程的实际权限…" : "已向 macOS 请求权限，请完成系统提示。"
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self = self else { return }
            do {
                let args = request.map { ["--request-permission", $0] } ?? ["--permissions"]
                let status = try JSONDecoder().decode(PermissionStatus.self, from: self.backend(args))
                DispatchQueue.main.async {
                    self.permissionStatus = status; self.permissionBusy = false
                    self.permissionMessage = status.keyboard && status.input_monitoring ? "系统权限已就绪，可以返回并启用宏。" : "授权后点击“重新检测”。系统不重复弹窗时，可直接打开设置添加当前应用。"
                }
            } catch {
                DispatchQueue.main.async {
                    self.permissionBusy = false
                    self.permissionMessage = "权限检测失败，请重新检测或打开系统设置。"
                }
            }
        }
    }
    func requestPermission(_ kind: String) {
        guard !permissionBusy else { return }
        if kind == "keyboard" {
            let options = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
            _ = AXIsProcessTrustedWithOptions(options)
        }
        refreshPermissions(request: kind)
    }
    func openPermissionSettings(_ kind: String) {
        let pane = kind == "keyboard" ? "Privacy_Accessibility" : "Privacy_ListenEvent"
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?\(pane)")!)
    }
    func revealCurrentApplication() {
        NSWorkspace.shared.activateFileViewerSelecting([Bundle.main.bundleURL])
    }
    func quitAfterConfig(completion: @escaping (Bool) -> Void) {
        pendingQuit = { [weak self] in
            guard let self = self, !self.dirty else { completion(false); return }
            self.stopPlayback { completion(true) }
        }
    }
    func togglePlayback() {
        guard !stopping else { return }
        if running { stopPlayback(); return }
        guard !document.bindings.isEmpty else { error = "先创建一个宏，再启用鼠标绑定。"; return }
        save { [weak self] saved in
            guard let self = self, saved, self.pendingQuit == nil else { return }
            self.startPlayback()
        }
    }
    private func startPlayback() {
        let p = Process(); p.executableURL = engineURL; p.arguments = ["--play", configURL.path]
        let pipe = Pipe(), output = Pipe(); control = pipe; p.standardInput = pipe; p.standardOutput = output; p.standardError = output
        p.terminationHandler = { [weak self] ended in
            let data = output.fileHandleForReading.readDataToEndOfFile()
            DispatchQueue.main.async {
                guard let self = self, self.process === ended else { return }
                let wasStopping = self.stopping
                self.process = nil; self.control = nil; self.running = false; self.stopping = false
                if ended.terminationStatus != 0 && !wasStopping {
                    let diagnostic = String(decoding: data, as: UTF8.self)
                    if diagnostic.contains("Cannot listen") {
                        self.showPermissions = true
                        self.requestPermission("input")
                    } else if diagnostic.contains("Accessibility") {
                        self.showPermissions = true
                        self.requestPermission("keyboard")
                    } else {
                        self.error = "宏播放失败，已停止。请检查系统权限后重试。"
                    }
                }
                self.message = "宏已停止。"
                let completions = self.stopCompletions; self.stopCompletions = []
                completions.forEach { $0() }
            }
        }
        do { try p.run(); process = p; running = true; message = "已启用鼠标绑定；按各宏的执行方式开始或停止。" } catch { control = nil; self.error = error.localizedDescription }
    }
    func stopPlayback(completion: (() -> Void)? = nil) {
        guard let p = process else { completion?(); return }
        if let completion = completion { stopCompletions.append(completion) }
        guard !stopping else { return }
        stopping = true; message = "正在停止，等待宏按键释放…"
        try? control?.fileHandleForWriting.close()
        // Never wait on the UI thread. A suspended helper must also be able to
        // handle the graceful stop signal and release its held keys.
        DispatchQueue.main.asyncAfter(deadline: .now() + 2) { [weak self] in
            guard let self = self, self.process === p, self.stopping, p.isRunning else { return }
            p.terminate()
            _ = Darwin.kill(p.processIdentifier, SIGCONT)
        }
    }
    func startRecording() {
        guard selected != nil, !stopping else { return }
        finishCapture()
        let request = captureRequest
        stopPlayback { [weak self] in
            guard let self = self, self.captureRequest == request else { return }
            self.beginRecording()
        }
    }
    private func beginRecording() {
        guard selected != nil else { return }
        held = []; lastTime = 0; recordingCount = 0; recordingBinding = selectedID
        recordingTiming = RecordingTiming(hasEvents: !(selected?.keys.isEmpty ?? true))
        recording = true; message = "正在录制 · 在此窗口按下键盘，点击结束录制完成。"
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp, .flagsChanged]) { [weak self] event in
            guard let self = self else { return event }
            if event.type == .keyDown && event.isARepeat { return nil }
            if event.type != .flagsChanged {
                for (code, pressed) in RecordingModifiers.reconcile(event.modifierFlags, held: self.held) {
                    self.record(code, down: pressed, timestamp: event.timestamp)
                }
            }
            let down: Bool
            if event.type == .flagsChanged {
                let flags: [UInt16: UInt] = [54: 0x10, 55: 0x08, 56: 0x02, 60: 0x04, 58: 0x20, 61: 0x40, 59: 0x01, 62: 0x2000]
                if let bit = flags[event.keyCode] { down = event.modifierFlags.rawValue & bit != 0 }
                else if event.keyCode == 63 { down = event.modifierFlags.contains(.function) }
                else if event.keyCode == 57 { down = event.modifierFlags.contains(.capsLock) }
                else { return nil }
            } else { down = event.type == .keyDown }
            self.record(event.keyCode, down: down, timestamp: event.timestamp)
            return nil
        }
    }
    private func record(_ code: UInt16, down: Bool, timestamp: TimeInterval) {
        guard recording, down != held.contains(code) else { return }
        // Reserve one release for each held key, including a new press.
        if down && recordingCount + held.count + 2 > 10000 { finishCapture(); return }
        let delay = useActualRecordingTime
            ? (lastTime == 0 ? 0 : max(0, min(600000, Int((timestamp - lastTime) * 1000))))
            : recordingTiming.delay(code: code, down: down, interval: recordingIntervalMS, press: recordingPressMS)
        recordingCount += 1; lastTime = timestamp
        if down { held.insert(code) } else { held.remove(code) }
        edit { $0.keys.append(MacroStep(key: KeyNames.fromCode(code), action: down ? "down" : "up", waitMS: delay)) }
    }
    func detectButton() {
        guard !stopping else { return }
        finishCapture()
        let request = captureRequest
        stopPlayback { [weak self] in
            guard let self = self, self.captureRequest == request else { return }
            self.beginDetectingButton()
        }
    }
    private func beginDetectingButton() {
        detecting = true; message = "在窗口空白处按下要绑定的鼠标按钮。"
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown]) { [weak self] event in
            guard let self = self else { return event }
            if event.type == .keyDown { if event.keyCode == 53 { self.finishCapture() }; return nil }
            let button = ButtonNames.fromEvent(event.buttonNumber)
            self.finishCapture(); self.assign(button); return nil
        }
    }
    func finishCapture() {
        captureRequest = UUID()
        if let monitor = monitor { NSEvent.removeMonitor(monitor) }; monitor = nil
        if recording {
            if selectedID == recordingBinding {
                for code in held.sorted() {
                    let delay = useActualRecordingTime ? 0 : recordingTiming.delay(code: code, down: false, interval: recordingIntervalMS, press: recordingPressMS)
                    edit { $0.keys.append(MacroStep(key: KeyNames.fromCode(code), action: "up", waitMS: delay)) }
                }
            }
            message = "录制完成，已添加到当前宏。"
        } else if detecting { message = "已结束按钮识别。" }
        recording = false; detecting = false; held = []; recordingBinding = nil
    }
}
