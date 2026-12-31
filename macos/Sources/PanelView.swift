import ServiceManagement
import SwiftUI

struct PanelView: View {
    let model: AppModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let status = model.status {
                StatusSection(status: status, blackout: model.blackout)
                SerialPortSection(port: model.serialPort, error: status.serialError)
                Divider()
                ListenSection(title: "Art-Net", listen: status.config.artnet, range: 0...32767,
                              error: status.artnetError) { new in model.change { $0.artnet = new } }
                ListenSection(title: "sACN", listen: status.config.sacn, range: 1...63999,
                              error: status.sacnError) { new in model.change { $0.sacn = new } }
                if status.serialPort == nil, status.config.sacn.mode != .off, status.source == nil {
                    note("Lightkey: patch the output universe to sACN \(status.config.sacn.universe) under Manage Fixtures.")
                }
                if status.config.artnet.mode == .network || status.config.sacn.mode == .network {
                    note(model.addresses.isEmpty
                        ? "This Mac is not connected to a network."
                        : "Address for other devices: \(model.addresses.joined(separator: ", "))")
                        .textSelection(.enabled)
                }
            } else {
                setup
            }
            if let problem = model.problem {
                Label(problem, systemImage: "exclamationmark.triangle.fill")
                    .font(.callout)
                    .foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Divider()
            footer
        }
        .padding(14)
        .frame(width: 320)
    }

    @ViewBuilder private var setup: some View {
        switch model.service {
        case .missing:
            Text("Driver not installed").font(.headline)
            note("The driver runs in the background and makes the interface available to lighting software. macOS asks for your permission once.")
            Button("Install Driver", action: model.installDriver).buttonStyle(.borderedProminent)
        case .needsApproval:
            Text("Permission needed").font(.headline)
            note("Turn on “Micro DMX” under Login Items & Extensions in System Settings.")
            Button("Open System Settings", action: SMAppService.openSystemSettingsLoginItems)
                .buttonStyle(.borderedProminent)
        case .enabled:
            Text("The driver is starting…").font(.headline)
            note("If this does not go away, remove the driver and install it again.")
        }
    }

    private var footer: some View {
        HStack {
            Toggle("Open at Login", isOn: Binding(get: { model.opensAtLogin }, set: { model.setOpensAtLogin($0) }))
                .toggleStyle(.checkbox)
            Spacer()
            Menu {
                if model.service != .missing {
                    Button("Remove Driver") { Task { await model.removeDriver() } }
                }
                if model.serialPort.state == .installed {
                    Button("Remove Serial Port", action: model.serialPort.remove)
                }
                Button("Quit (Driver Keeps Running)") { NSApp.terminate(nil) }
            } label: {
                Image(systemName: "ellipsis.circle").accessibilityLabel("More")
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .fixedSize()
        }
    }
}

private func note(_ text: LocalizedStringKey) -> some View {
    Text(text)
        .font(.callout)
        .foregroundStyle(.secondary)
        .fixedSize(horizontal: false, vertical: true)
}

private struct StatusSection: View {
    let status: DriverStatus
    let blackout: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Label {
                Text(status.device == nil ? "No interface" : "Interface connected").font(.headline)
            } icon: {
                Image(systemName: status.device == nil ? "cable.connector.slash" : "checkmark.circle.fill")
                    .foregroundStyle(status.device == nil ? Color.secondary : .green)
            }
            if status.device == nil {
                note("Plug in the SoundSwitch DMX Micro Interface and quit the SoundSwitch app.")
            } else {
                HStack(alignment: .firstTextBaseline) {
                    source
                    Spacer()
                    if status.source == nil {
                        Button("All Channels Off", action: blackout).controlSize(.small)
                    }
                }
            }
        }
    }

    private var source: some View {
        switch status.source {
        case nil: note("Not receiving DMX")
        case let source? where source.kind == .serial: note("Controlled over the virtual serial port")
        case let source? where source.kind == .artnet: note("Controlled over Art-Net by \(source.address)")
        case let source?: note("Controlled over sACN by \(source.name) (\(source.address))")
        }
    }
}

private struct SerialPortSection: View {
    let port: SerialPort
    let error: String?

    var body: some View {
        switch port.state {
        case .notIncluded:
            EmptyView()
        case .missing, .installing:
            VStack(alignment: .leading, spacing: 6) {
                note("With a serial port, Lightkey finds the interface like any other USB DMX interface.")
                Button("Add Serial Port", action: port.install)
                    .buttonStyle(.borderedProminent)
                    .disabled(port.state == .installing)
                problem
            }
        case .needsApproval:
            VStack(alignment: .leading, spacing: 6) {
                note("Turn on “Micro DMX” under Login Items & Extensions > Driver Extensions in System Settings.")
                Button("Open System Settings", action: SMAppService.openSystemSettingsLoginItems)
                    .buttonStyle(.borderedProminent)
            }
        case .needsRestart:
            note("Restart this Mac to finish the change to the serial port.")
        case .installed:
            VStack(alignment: .leading, spacing: 6) {
                note("Available in Lightkey as a USB DMX interface")
                if let error { note("\(error)") }
                problem
            }
        }
    }

    @ViewBuilder private var problem: some View {
        if let problem = port.problem { note("\(problem)") }
    }
}

private struct ListenSection: View {
    let title: String
    let listen: Listen
    let range: ClosedRange<Int>
    let error: String?
    let change: (Listen) -> Void

    @State private var entersOther = false
    @State private var other = ""

    private var common: [Int] {
        let first = Array(range.lowerBound..<(range.lowerBound + 16))
        return first.contains(listen.universe) ? first : first + [listen.universe]
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Picker(selection: Binding(get: { listen.mode }, set: { change(Listen(mode: $0, universe: listen.universe)) })) {
                Text("Off").tag(Listen.Mode.off)
                Text("This Mac").tag(Listen.Mode.local)
                Text("Network").tag(Listen.Mode.network)
            } label: {
                Text(verbatim: title).frame(width: 60, alignment: .leading)
            }
            .pickerStyle(.segmented)

            if listen.mode != .off {
                HStack {
                    Picker("Universe", selection: Binding(
                        get: { entersOther ? -1 : listen.universe },
                        set: { value in
                            entersOther = value < 0
                            if value >= 0 { change(Listen(mode: listen.mode, universe: value)) }
                        })) {
                        ForEach(common, id: \.self) { Text(verbatim: "\($0)").tag($0) }
                        Divider()
                        Text("Other…").tag(-1)
                    }
                    .fixedSize()
                    if entersOther {
                        TextField("Universe", text: $other, prompt: Text(verbatim: "\(range.lowerBound)–\(range.upperBound)"))
                            .labelsHidden()
                            .onSubmit(applyOther)
                        Button("Apply", action: applyOther).disabled(!(Int(other).map(range.contains) ?? false))
                    }
                }
                .padding(.leading, 68)
            }
            if let error { note("\(error)") }
        }
    }

    private func applyOther() {
        guard let value = Int(other), range.contains(value) else { return }
        change(Listen(mode: listen.mode, universe: value))
        entersOther = false
        other = ""
    }
}
