import SwiftUI

@main
struct MicroDMXApp: App {
    @State private var model = AppModel()

    var body: some Scene {
        MenuBarExtra {
            PanelView(model: model)
        } label: {
            Image(systemName: model.status?.device == nil ? "lightbulb.led" : "lightbulb.led.fill")
                .accessibilityLabel("Micro DMX")
        }
        .menuBarExtraStyle(.window)
    }
}
