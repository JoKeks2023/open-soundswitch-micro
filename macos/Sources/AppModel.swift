import Foundation
import Observation
import ServiceManagement

@MainActor @Observable
final class AppModel {
    enum Service { case missing, needsApproval, enabled }

    private(set) var status: DriverStatus?
    private(set) var service = Service.missing
    private(set) var addresses: [String] = []
    private(set) var opensAtLogin = false
    var problem: String?
    let serialPort = SerialPort()

    private let daemon = SMAppService.daemon(plistName: "com.jorisconrad.microdmx.driver.plist")
    private let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
    private var replacedOldDriver = false
    private var secondsWithoutAnswer = 0

    init() {
        Task {
            while true {
                await refresh()
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }

    func refresh() async {
        service = switch daemon.status {
        case .enabled: .enabled
        case .requiresApproval: .needsApproval
        default: .missing
        }
        opensAtLogin = SMAppService.mainApp.status == .enabled
        addresses = Self.localAddresses()
        serialPort.refresh()
        let new = try? await DriverClient.status()
        if new != status { status = new }

        // After an app update the old driver is still running. If the app was replaced in the
        // meantime, macOS cannot find the driver any more until it is registered again.
        secondsWithoutAnswer = service == .enabled && status == nil ? secondsWithoutAnswer + 1 : 0
        let isOld = status.map { $0.version != version } ?? false
        if service == .enabled, isOld || secondsWithoutAnswer > 15, !replacedOldDriver {
            replacedOldDriver = true
            await removeDriver()
            installDriver()
        }
    }

    func installDriver() {
        attempt { try daemon.register() }
        if daemon.status == .requiresApproval { SMAppService.openSystemSettingsLoginItems() }
    }

    func removeDriver() async {
        do { try await daemon.unregister() } catch { problem = error.localizedDescription }
    }

    func setOpensAtLogin(_ on: Bool) {
        attempt { on ? try SMAppService.mainApp.register() : try SMAppService.mainApp.unregister() }
        opensAtLogin = SMAppService.mainApp.status == .enabled
    }

    func change(_ edit: (inout DriverConfig) -> Void) {
        guard var config = status?.config else { return }
        edit(&config)
        guard config != status?.config else { return }
        status?.config = config
        Task {
            do {
                status = try await DriverClient.apply(config)
                problem = nil
            } catch {
                problem = error.localizedDescription
            }
        }
    }

    func blackout() {
        Task {
            do { try await DriverClient.blackout() } catch { problem = error.localizedDescription }
        }
    }

    private func attempt(_ action: () throws -> Void) {
        do {
            try action()
            problem = nil
        } catch {
            // Registering reports an error while the approval is still missing; the view shows that anyway.
            if daemon.status != .requiresApproval { problem = error.localizedDescription }
        }
    }

    /// IPv4 addresses under which other devices reach this Mac.
    private static func localAddresses() -> [String] {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0 else { return [] }
        defer { freeifaddrs(list) }
        return sequence(first: list, next: { $0?.pointee.ifa_next }).compactMap { entry in
            guard let interface = entry?.pointee, let address = interface.ifa_addr,
                  address.pointee.sa_family == sa_family_t(AF_INET),
                  String(cString: interface.ifa_name).hasPrefix("en")
            else { return nil }
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            getnameinfo(address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST)
            let text = String(decoding: host.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self)
            return text.hasPrefix("169.254.") ? nil : text
        }
    }
}
