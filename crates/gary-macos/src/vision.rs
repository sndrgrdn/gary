#![allow(unsafe_code)]

//! Safe Vision framework availability check (`VNRecognizeTextRequest` and `VNDetectBarcodesRequest`).

/// Read-only verification that macOS Vision text & barcode requests initialize cleanly.
#[must_use]
pub fn vision_requests_available() -> bool {
    // SAFETY: Default-initializing Vision request objects performs no I/O or UI mutation.
    unsafe {
        let text_req = objc2_vision::VNRecognizeTextRequest::new();
        let code_req = objc2_vision::VNDetectBarcodesRequest::new();
        text_req.revision() > 0 && code_req.revision() > 0
    }
}
