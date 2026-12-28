import Foundation
import SwiftUI
import Testing
import UIKit

@testable import Rush

/// Decisions, your answers to them, and the way back to both.
struct DecisionTests {
    private static let look: JSON = [
        "ID": "1", "Header": "Look", "Text": "Which?",
        "Options": [["Key": "a", "Label": "Tabs", "Picked": true], ["Key": "b", "Label": "A list", "Preview": "- one"]],
    ]
    private static let ship: JSON = [
        "ID": "2", "Header": "Ship", "Text": "", "Options": [["Key": "a", "Label": "Now"], ["Key": "b", "Label": "Later"]],
    ]
    private let asks = [look, ship]

    private func asked(_ id: String, _ l: [JSON]) -> (String, JSON) {
        let d: JSON = ["Before": "Done.", "After": "", "Asks": .array(l)]
        return ("message", ["Role": "assistant", "ID": .string(id), "Parts": [["Kind": 0, "Text": "Done.\n\nDecisions: …", "Decisions": d]]])
    }

    private func mine(_ id: String, _ t: String) -> (String, JSON) {
        ("message", ["Role": "user", "ID": .string(id), "Parts": [["Kind": 0, "Text": .string(t)]]])
    }

    private func rows(_ l: [(String, JSON)]) -> [Row] {
        var t = Transcript()
        for (k, v) in l { t.apply(k, v, machine: "mac", account: nil) }
        return t.rows(last: 40, atWork: false) { MDBlock.parse($0) }.rows
    }

    @Test(arguments: [
        ("1a. Look: Tabs\n\n2: when it's green\nand tested", ["Look=Tabs", "Ship=when it's green\nand tested"], ""),
        ("1b 2a", ["Look=A list", "Ship=Now"], ""),
        ("Nice work.\n\n2b. Ship: Later", ["Ship=Later"], "Nice work."),
        ("1 more thing: 2 tabs", [], "1 more thing: 2 tabs"),
        ("9a. Other: x", [], "9a. Other: x"),
    ])
    func answersAreReadFromAMessage(_ t: String, _ want: [String], _ rest: String) {
        let r = Answers.read(t, asks)
        #expect(r.said.map { "\($0.topic)=\($0.text)" } == want)
        #expect(r.rest == rest)
    }

    @Test func whatIsSentReadsBack() {
        var s = Deciding(id: "x", asks: asks)
        #expect(s.picks == [0: "Tabs"] && !s.touched, "starts from what's suggested")
        s.own[1] = "after lunch"
        let t = Answers.text(asks, s)
        #expect(t == "1a. Look: Tabs\n\n2: after lunch")
        #expect(Answers.read(t, asks).said.map(\.text) == ["Tabs", "after lunch"])
    }

    @Test func answersStandWhereTheyWereAsked() throws {
        let r = rows([asked("q", asks), mine("a", "1a. Look: Tabs"), mine("b", "Changing my answer:\n\n1b. Look: A list")])
        let d = try #require(r[0].block)
        #expect(d.replied && d.latest && d.answers["1"]?.label == "A list" && d.answers["2"] == nil)
        #expect(r[1].reply?.said.map(\.text) == ["Tabs"] && r[1].reply?.changes == false)
        #expect(r[2].reply?.changes == true && r[2].reply?.rest == "")
        #expect(r[1].reply?.to.answers["1"]?.label == "A list", "opened, it's as it stands now")
    }

    @Test func passedOverIsStillThereToAnswer() throws {
        let r = rows([asked("q", asks), mine("a", "do something else")])
        let d = try #require(r[0].block)
        #expect(d.replied && d.answers.isEmpty && r[1].reply == nil)
        #expect(Answers.change(d, Deciding(d)) == "1a. Look: Tabs")
    }

    /// Numbers would be taken as answers to the latest: earlier ones go by
    /// their topic.
    @Test func earlierOnesChangeByTopic() throws {
        let first = rows([asked("q", [Self.look]), mine("a", "1a"), asked("r", [["ID": "1", "Header": "Name", "Options": Self.ship["Options"]]])])
        let d = try #require(first[0].block)
        #expect(!d.latest)
        var s = Deciding(d)
        #expect(Answers.change(d, s) == "", "nothing's different yet")
        s.picks[0] = "A list"
        let t = Answers.change(d, s)
        #expect(t == "Changing my answers to earlier decisions:\n\n- Look: A list")
        let r = rows([asked("q", [Self.look]), mine("a", "1a"), asked("r", [["ID": "1", "Header": "Name", "Options": Self.ship["Options"]]]), mine("b", t)])
        #expect(r[0].block?.answers["1"]?.label == "A list")
        #expect(r[2].block?.answers.isEmpty == true)
        #expect(r[3].reply?.said.map(\.text) == ["A list"])
    }

    @Test func onlyWhatATurnEndsWithIsAsked() {
        let call: JSON = ["Role": "assistant", "Parts": [["Kind": 2, "Call": ["ID": "c", "Name": "Bash", "Kind": 1, "Input": [:]]]]]
        #expect(rows([asked("q", asks), ("message", call)])[0].block == nil)
    }

    @Test func halfWrittenOnesWait() {
        #expect(Answers.cut("Done.\n\n**Decisions:**\n1. **Lo") == "Done.\n")
        #expect(Answers.cut("Two decisions made.\nMore") == "Two decisions made.\nMore")
    }

    @Test func savedAndReadBack() {
        var t = Transcript()
        for (k, v) in [asked("q", asks), mine("a", "1b")] { t.apply(k, v, at: 1_700_000_000_000, machine: "mac", account: nil) }
        let b = Transcript(saved: t.saved(last: 10)).rows(last: 9, atWork: false) { _ in [] }.rows
        #expect(b.first?.block?.answers["1"]?.label == "A list")
        #expect(b.first?.at == Date(timeIntervalSince1970: 1_700_000_000))
    }
}

/// How much of a conversation there is to look at as it opens.
struct OpeningTests {
    private func say(_ id: String) -> JSON { ["Role": "assistant", "ID": .string(id), "Parts": [["Kind": 0, "Text": .string("said " + id)]]] }
    private func call(_ id: String) -> JSON { ["Role": "assistant", "Parts": [["Kind": 2, "Call": ["ID": .string(id), "Name": "Bash", "Kind": 1, "Input": ["Command": "ls"]]]]] }

    /// Three hundred calls are one row: the saved copy is as many rows, not
    /// as many calls.
    @Test func aLongRunOfCallsDoesntCrowdOutTheRest() {
        var t = Transcript()
        for n in 0..<20 { t.apply("message", say("m\(n)"), machine: "mac", account: nil) }
        for n in 0..<300 { t.apply("message", call("c\(n)"), machine: "mac", account: nil) }
        let back = Transcript(saved: t.saved(rows: 12, most: 800))
        #expect(back.rows(last: 40, atWork: false) { _ in [] }.rows.count == 12)
        #expect(t.saved(rows: 12, most: 100).count == 100)
    }

    @Test func timePassedIsSaid() {
        var t = Transcript()
        let noon = Calendar.current.date(bySettingHour: 12, minute: 0, second: 0, of: .now)!.timeIntervalSince1970 * 1000
        for (id, min) in [("a", 0.0), ("b", 5), ("c", 90)] { t.apply("message", say(id), at: noon + min * 60_000, machine: "mac", account: nil) }
        let marks = t.rows(last: 9, atWork: false) { _ in [] }.rows.map { $0.mark != nil }
        #expect(marks == [true, false, true], "the first, and what came after a pause")
    }
}

/// The message box: as tall as what's in it, and one line once it's sent.
@MainActor struct MessageFieldTests {
    @Observable final class Words { var text = "" }

    struct Box: View {
        @Bindable var words: Words
        var body: some View { MessageField(placeholder: "Message", text: $words.text).frame(width: 300) }
    }

    @Test func sentItIsEmptyAndOneLineAgain() throws {
        let words = Words(), host = UIHostingController(rootView: Box(words: words))
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 300, height: 600))
        window.rootViewController = host
        window.isHidden = false
        func field(_ v: UIView) -> MessageField.Field? { v as? MessageField.Field ?? v.subviews.lazy.compactMap(field).first }
        func height() -> CGFloat {
            host.view.setNeedsLayout()
            host.view.layoutIfNeeded()
            return field(host.view)?.frame.height ?? 0
        }
        #expect(height() == 48)
        words.text = "one\ntwo\nthree\nfour"
        RunLoop.main.run(until: .now + 0.05)
        #expect(height() > 80)
        let f = try #require(field(host.view))
        #expect(f.text == words.text)
        // As the send button does.
        words.text = ""
        RunLoop.main.run(until: .now + 0.05)
        #expect(height() == 48)
        #expect(f.text.isEmpty && !f.hint.isHidden && !f.isScrollEnabled)
        words.text = String(repeating: "line\n", count: 40)
        RunLoop.main.run(until: .now + 0.05)
        #expect(height() < 180 && f.isScrollEnabled, "six lines, then it scrolls")
    }
}
