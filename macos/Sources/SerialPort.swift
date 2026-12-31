import Foundation
import Observation
import SystemExtensions

/// Installs the driver extension that adds a serial port for software such as Lightkey.
@MainActor @Observable
final class SerialPort: NSObject {
    enum State { case notIncluded, missing, installing, needsApproval, needsRestart, installed }

    private(set) var state = State.notIncluded
    private(set) var problem: String?

    private static let path = "/dev/cu.usbserial-SoundSwitch"
    private let identifier = Bundle.main.bundleIdentifier.map { $0 + ".serial" } ?? ""
    /// Only builds signed for registered Macs contain the extension, see macos/build.sh.
    private let isIncluded: Bool

    override init() {
        isIncluded = FileManager.default.fileExists(
            atPath: Bundle.main.bundlePath + "/Contents/Library/SystemExtensions/\(identifier).dext")
        super.init()
        refresh()
        // Replaces the extension after an app update; does nothing if it is the same version.
        if state == .installed { request(.activationRequest(forExtensionWithIdentifier: identifier, queue: .main)) }
    }

    func refresh() {
        if !isIncluded {
            state = .notIncluded
        } else if FileManager.default.fileExists(atPath: Self.path) {
            state = .installed
        } else if state == .installed || state == .notIncluded {
            state = .missing
        }
    }

    func install() {
        problem = nil
        state = .installing
        request(.activationRequest(forExtensionWithIdentifier: identifier, queue: .main))
    }

    func remove() {
        problem = nil
        request(.deactivationRequest(forExtensionWithIdentifier: identifier, queue: .main))
    }

    private func request(_ request: OSSystemExtensionRequest) {
        request.delegate = self
        OSSystemExtensionManager.shared.submitRequest(request)
    }
}

// The requests above deliver to the main queue.
extension SerialPort: OSSystemExtensionRequestDelegate {
    nonisolated func request(_ request: OSSystemExtensionRequest,
                             actionForReplacingExtension existing: OSSystemExtensionProperties,
                             withExtension new: OSSystemExtensionProperties) -> OSSystemExtensionRequest.ReplacementAction {
        .replace
    }

    nonisolated func requestNeedsUserApproval(_ request: OSSystemExtensionRequest) {
        MainActor.assumeIsolated { state = .needsApproval }
    }

    nonisolated func request(_ request: OSSystemExtensionRequest,
                             didFinishWithResult result: OSSystemExtensionRequest.Result) {
        MainActor.assumeIsolated {
            state = result == .willCompleteAfterReboot ? .needsRestart : .missing
            refresh()
        }
    }

    nonisolated func request(_ request: OSSystemExtensionRequest, didFailWithError error: any Error) {
        let error = error as NSError
        MainActor.assumeIsolated {
            problem = "\(error.localizedDescription) (\(error.domain) \(error.code))"
            state = .missing
            refresh()
        }
    }
}
