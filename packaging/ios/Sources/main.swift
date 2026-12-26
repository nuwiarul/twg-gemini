import Foundation
import UIKit
import UniformTypeIdentifiers

private final class TwgIosBridge: NSObject, UIDocumentPickerDelegate {
    static let shared = TwgIosBridge()

    private var activeSlotId: String?
    private weak var hiddenTextField: UITextField?

    func configureSandboxDataDir() {
        let fm = FileManager.default
        if let appSupport = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask).first {
            let dataDir = appSupport.appendingPathComponent("TWG-3D", isDirectory: true)
            try? fm.createDirectory(at: dataDir, withIntermediateDirectories: true)
            dataDir.path.withCString { cPath in
                twg_mobile_set_data_dir(cPath)
            }
        }
    }

    func installOrientationObservers() {
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(handleAppOrientationTrigger),
            name: UIApplication.didBecomeActiveNotification,
            object: nil
        )
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(handleAppOrientationTrigger),
            name: UIDevice.orientationDidChangeNotification,
            object: nil
        )
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(handleKeyboardFrameChange(_:)),
            name: UIResponder.keyboardWillChangeFrameNotification,
            object: nil
        )
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(handleKeyboardWillHide(_:)),
            name: UIResponder.keyboardWillHideNotification,
            object: nil
        )
    }

    @objc private func handleKeyboardFrameChange(_ notification: Notification) {
        guard let userInfo = notification.userInfo,
              let frameVal = userInfo[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
        else {
            return
        }
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = scenes.flatMap { $0.windows }.first(where: { $0.isKeyWindow })
            ?? scenes.flatMap { $0.windows }.first
        guard let window else { return }

        let kbInWindow = window.convert(frameVal, from: nil)
        let bounds = window.bounds
        // Only treat docked bottom keyboards as a viewport inset; ignore floating iPad keyboards
        // or off-screen frames so hardware/floating keyboard users keep full screen height.
        let isDocked = kbInWindow.width >= bounds.width * 0.75
            && kbInWindow.maxY >= bounds.maxY - 20.0
        let overlap = isDocked ? max(0.0, bounds.maxY - kbInWindow.minY) : 0.0
        twg_mobile_set_keyboard_inset(Float(overlap))
    }

    @objc private func handleKeyboardWillHide(_ notification: Notification) {
        twg_mobile_set_keyboard_inset(0.0)
    }

    @objc private func handleAppOrientationTrigger() {
        enforceLandscapeOrientation()
    }

    func enforceLandscapeOrientation() {
        DispatchQueue.main.async {
            if #available(iOS 16.0, *) {
                for scene in UIApplication.shared.connectedScenes {
                    guard let windowScene = scene as? UIWindowScene else { continue }
                    for window in windowScene.windows {
                        window.rootViewController?.setNeedsUpdateOfSupportedInterfaceOrientations()
                    }
                    let current = windowScene.interfaceOrientation
                    if !current.isLandscape {
                        let prefs = UIWindowScene.GeometryPreferences.iOS(interfaceOrientations: .landscape)
                        windowScene.requestGeometryUpdate(prefs) { error in
                            NSLog("TWG-3D landscape geometry update: %@", error.localizedDescription)
                        }
                    }
                }
            }
        }
    }

    func presentFilePicker(slotId: String, title: String, extensionsCsv: String) {
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            guard let presenter = Self.topViewController() else { return }

            self.activeSlotId = slotId
            let contentTypes = Self.resolveUTTypes(extensionsCsv: extensionsCsv)
            let picker = UIDocumentPickerViewController(forOpeningContentTypes: contentTypes, asCopy: true)
            picker.delegate = self
            picker.allowsMultipleSelection = false
            picker.title = title
            if let popover = picker.popoverPresentationController {
                popover.sourceView = presenter.view
                popover.sourceRect = CGRect(
                    x: presenter.view.bounds.midX,
                    y: presenter.view.bounds.midY,
                    width: 1,
                    height: 1
                )
            }
            presenter.present(picker, animated: true)
        }
    }

    func setSoftKeyboardVisible(_ visible: Bool) {
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            guard let presenter = Self.topViewController() else { return }
            if visible {
                if self.hiddenTextField == nil {
                    let tf = UITextField(frame: CGRect(x: -1000, y: -1000, width: 10, height: 10))
                    tf.autocorrectionType = .no
                    tf.autocapitalizationType = .none
                    presenter.view.addSubview(tf)
                    self.hiddenTextField = tf
                }
                self.hiddenTextField?.becomeFirstResponder()
            } else {
                self.hiddenTextField?.resignFirstResponder()
                presenter.view.endEditing(true)
            }
        }
    }

    func setClipboardText(_ text: String) {
        DispatchQueue.main.async {
            UIPasteboard.general.string = text
        }
    }

    func requestClipboardText() {
        DispatchQueue.main.async {
            guard let text = UIPasteboard.general.string, !text.isEmpty else { return }
            text.withCString { cText in
                twg_mobile_deliver_clipboard_text(cText)
            }
        }
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let url = urls.first, let slotId = activeSlotId else { return }
        activeSlotId = nil

        let fm = FileManager.default
        let appSupport = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? fm.temporaryDirectory
        let uploadsDir = appSupport
            .appendingPathComponent("TWG-3D", isDirectory: true)
            .appendingPathComponent("picked_uploads", isDirectory: true)
        try? fm.createDirectory(at: uploadsDir, withIntermediateDirectories: true)

        let safeName = url.lastPathComponent.replacingOccurrences(of: " ", with: "_")
        let dest = uploadsDir.appendingPathComponent("\(Int(Date().timeIntervalSince1970))_\(safeName)")

        let accessed = url.startAccessingSecurityScopedResource()
        defer {
            if accessed {
                url.stopAccessingSecurityScopedResource()
            }
        }

        do {
            if fm.fileExists(atPath: dest.path) {
                try fm.removeItem(at: dest)
            }
            try fm.copyItem(at: url, to: dest)
            slotId.withCString { cSlot in
                dest.path.withCString { cPath in
                    twg_mobile_deliver_picked_file(cSlot, cPath)
                }
            }
        } catch {
            NSLog("TWG-3D iPad file picker copy failed: %@", error.localizedDescription)
        }
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        activeSlotId = nil
    }

    private static func resolveUTTypes(extensionsCsv: String) -> [UTType] {
        let exts = extensionsCsv
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
            .filter { !$0.isEmpty }
        var types: [UTType] = []
        for ext in exts {
            if let ut = UTType(filenameExtension: ext) {
                types.append(ut)
            }
        }
        return types.isEmpty ? [.item, .data] : types
    }

    private static func topViewController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let keyWindow = scenes.flatMap { $0.windows }.first(where: { $0.isKeyWindow })
            ?? scenes.flatMap { $0.windows }.first
        var vc = keyWindow?.rootViewController
        while let presented = vc?.presentedViewController {
            vc = presented
        }
        return vc
    }
}

private func iosFilePickerCallback(
    slotId: UnsafePointer<CChar>?,
    title: UnsafePointer<CChar>?,
    extensionsCsv: UnsafePointer<CChar>?
) {
    let slot = slotId.map { String(cString: $0) } ?? ""
    let titleStr = title.map { String(cString: $0) } ?? "Pilih File"
    let exts = extensionsCsv.map { String(cString: $0) } ?? ""
    TwgIosBridge.shared.presentFilePicker(slotId: slot, title: titleStr, extensionsCsv: exts)
}

private func iosKeyboardCallback(visible: Bool) {
    TwgIosBridge.shared.setSoftKeyboardVisible(visible)
}

private func iosOrientationCallback() {
    TwgIosBridge.shared.enforceLandscapeOrientation()
}

private func iosSetClipboardCallback(text: UnsafePointer<CChar>?) {
    guard let text else { return }
    TwgIosBridge.shared.setClipboardText(String(cString: text))
}

private func iosRequestClipboardCallback() {
    TwgIosBridge.shared.requestClipboardText()
}

TwgIosBridge.shared.configureSandboxDataDir()
TwgIosBridge.shared.installOrientationObservers()
twg_mobile_register_file_picker(iosFilePickerCallback)
twg_mobile_register_keyboard_handler(iosKeyboardCallback)
twg_mobile_register_orientation_handler(iosOrientationCallback)
twg_mobile_register_clipboard_handlers(iosSetClipboardCallback, iosRequestClipboardCallback)
TwgNativeMedia.registerCallbacks()

// Hand off main thread to Bevy + winit iOS application loop.
twg_ios_main()
