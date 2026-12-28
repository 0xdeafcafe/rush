import SwiftUI

/// Whose work it is: its project, then the machine it's on, each with its
/// own mark so that two of one name are told apart. At the head of a row,
/// over its name. Either is left out where the heading says it.
struct Whence: View {
    var project = ""
    var machine = ""

    var isEmpty: Bool { project.isEmpty && machine.isEmpty }

    var body: some View {
        HStack(spacing: 10) {
            if !project.isEmpty {
                mark("folder.fill", project, Rush.accent).foregroundStyle(Rush.text).fontWeight(.semibold).layoutPriority(1)
            }
            if !machine.isEmpty {
                mark(DeviceTag.symbol(machine), machine, Rush.soft).foregroundStyle(Rush.soft).fontWeight(.medium)
            }
        }
        .font(.footnote)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([project, machine.isEmpty ? "" : "on \(machine)"].filter { !$0.isEmpty }.joined(separator: ", "))
    }

    private func mark(_ symbol: String, _ words: String, _ ink: Color) -> some View {
        HStack(spacing: 4) {
            Image(systemName: symbol).imageScale(.small).foregroundStyle(ink)
            Text(words).lineLimit(1).truncationMode(.middle)
        }
    }
}
