import AppKit

let args = Array(CommandLine.arguments.dropFirst())
guard args.count == 4, let count = Int(args[0]), count > 0 else {
  fatalError("Usage: launch ROUNDS NiceGit.app GitKraken.app Sourcetree.app")
}
let apps = args.dropFirst().map { URL(fileURLWithPath: $0) }
guard apps.map({ $0.lastPathComponent }) == ["NiceGit.app", "GitKraken.app", "Sourcetree.app"],
  apps.allSatisfy({ Bundle(url: $0)?.executableURL != nil })
else {
  fatalError("Pass the three installed app paths in the order shown above.")
}
let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
let fm = FileManager.default
try fm.createDirectory(
  at: base, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
defer { try? fm.removeItem(at: base) }

// Time only the launch interval. Keep the child alive briefly to reject
// processes that hand off to an existing instance and exit immediately.
func measure(_ app: URL, _ round: Int) throws {
  let bundle = Bundle(url: app)!
  let name = app.deletingPathExtension().lastPathComponent
  let home = base.appendingPathComponent("\(round)-\(name)")
  try fm.createDirectory(
    at: home.appendingPathComponent("Library/Application Support"),
    withIntermediateDirectories: true)
  let task = Process()
  task.executableURL = bundle.executableURL!
  task.environment = [
    "HOME": home.path, "CFFIXED_USER_HOME": home.path, "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
    "TMPDIR": home.path + "/", "LANG": "en_US.UTF-8",
  ]
  task.currentDirectoryURL = home
  if name == "GitKraken" {
    task.arguments = ["--user-data-dir=" + home.appendingPathComponent("profile").path]
  }
  task.standardError = FileHandle.nullDevice
  task.standardOutput = FileHandle.nullDevice
  func now() -> Double { ProcessInfo.processInfo.systemUptime }
  let start = now()
  try task.run()
  defer {
    // Only stop the benchmark process, never an existing session.
    if task.isRunning { task.terminate() }
    for _ in 0..<15 where task.isRunning { Thread.sleep(forTimeInterval: 0.05) }
    if task.isRunning {
      kill(task.processIdentifier, SIGKILL)
      task.waitUntilExit()
    }
    Thread.sleep(forTimeInterval: 1)
  }
  var ms = -1
  while task.isRunning && now() - start < 20 {
    if NSRunningApplication(processIdentifier: task.processIdentifier)?.isFinishedLaunching == true
    {
      ms = Int(((now() - start) * 1000).rounded())
      break
    }
    RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.005))
  }
  Thread.sleep(forTimeInterval: 2)
  guard task.isRunning && ms >= 0 else {
    throw NSError(
      domain: "LaunchBenchmark", code: 1,
      userInfo: [NSLocalizedDescriptionKey: "Invalid launch of \(name) in round \(round)"])
  }
  print(
    "\(round),\(name),\(bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString")!),\(ms)")
  fflush(stdout)
}
print("round,client,version,ms")
// The first pass warms caches. Exclude round zero from the medians.
for round in 0...count {
  for i in apps.indices { try measure(apps[(i + round) % apps.count], round) }
}
