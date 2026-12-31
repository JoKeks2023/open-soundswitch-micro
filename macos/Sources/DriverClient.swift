import Foundation

struct Listen: Codable, Equatable {
    enum Mode: String, Codable, CaseIterable { case off, local, network }
    var mode: Mode
    var universe: Int
}

struct DriverConfig: Codable, Equatable {
    var sacn: Listen
    var artnet: Listen
}

struct DriverStatus: Decodable, Equatable {
    struct Device: Decodable, Equatable { var name: String }
    struct Source: Decodable, Equatable {
        enum Kind: String, Decodable { case serial, sacn, artnet }
        var kind: Kind
        var name: String
        var address: String
    }

    var version: String
    var device: Device?
    var deviceError: String?
    var serialPort: String?
    var serialError: String?
    var sacnError: String?
    var artnetError: String?
    var source: Source?
    var config: DriverConfig
}

/// Talks to the driver's control socket: one JSON line there, one back.
enum DriverClient {
    struct Failure: LocalizedError {
        var errorDescription: String?
    }

    /// Can be redirected for development, for example to a driver running with --simulate.
    private static let path = ProcessInfo.processInfo.environment["MICRODMX_SOCKET"] ?? "/var/run/ssmicro.sock"

    static func status() async throws -> DriverStatus { try await send(["cmd": "status"]) }

    static func apply(_ config: DriverConfig) async throws -> DriverStatus {
        let object = try JSONSerialization.jsonObject(with: JSONEncoder().encode(config))
        return try await send(["cmd": "set", "config": object])
    }

    static func blackout() async throws {
        struct Answer: Decodable {}
        let _: Answer = try await send(["cmd": "blackout"])
    }

    private struct Problem: Decodable { var error: String? }

    private static func send<Answer: Decodable>(_ command: [String: Any]) async throws -> Answer {
        let request = try JSONSerialization.data(withJSONObject: command) + Data("\n".utf8)
        let answer = try await Task.detached { try exchange(request) }.value
        if let error = try JSONDecoder().decode(Problem.self, from: answer).error {
            throw Failure(errorDescription: error)
        }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(Answer.self, from: answer)
    }

    private static func exchange(_ request: Data) throws -> Data {
        let descriptor = socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        var timeout = timeval(tv_sec: 2, tv_usec: 0)
        setsockopt(descriptor, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        var one: Int32 = 1
        setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))

        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8.prefix($0.count - 1)) }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connected == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        try handle.write(contentsOf: request)
        return try handle.readToEnd() ?? Data()
    }
}
