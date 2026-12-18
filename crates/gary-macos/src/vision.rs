#![allow(unsafe_code)]

//! Safe Vision framework OCR (`VNRecognizeTextRequest`) and barcode (`VNDetectBarcodesRequest`) wrapper.

use std::path::Path;

use gary_types::BarcodeResult;
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};
use objc2_vision::{
    VNDetectBarcodesRequest, VNImageRequestHandler, VNRecognizeTextRequest, VNRequest,
};

/// Read-only verification that macOS Vision text & barcode requests initialize cleanly.
#[must_use]
pub fn vision_requests_available() -> bool {
    // SAFETY: Default-initializing Vision request objects performs no I/O or UI mutation.
    unsafe {
        let text_req = VNRecognizeTextRequest::new();
        let code_req = VNDetectBarcodesRequest::new();
        text_req.revision() > 0 && code_req.revision() > 0
    }
}

/// Extracts recognized text lines from an image file using Apple Vision.
pub fn read_text(image_path: &str) -> Result<String, String> {
    if !Path::new(image_path).is_file() {
        return Err(format!("image file not found: {image_path}"));
    }
    let ns_path = NSString::from_str(image_path);
    let url = NSURL::fileURLWithPath(&ns_path);
    let opts = NSDictionary::new();
    // SAFETY: Valid file URL, empty options dictionary, and standard Vision OCR request.
    unsafe {
        let handler =
            VNImageRequestHandler::initWithURL_options(VNImageRequestHandler::alloc(), &url, &opts);
        let req = VNRecognizeTextRequest::new();
        req.setAutomaticallyDetectsLanguage(true);
        let base: &VNRequest = &req;
        let requests = NSArray::from_slice(&[base]);
        handler
            .performRequests_error(&requests)
            .map_err(|e| format!("Vision text recognition failed: {e}"))?;

        let mut lines = Vec::new();
        if let Some(results) = req.results() {
            for obs in results.iter() {
                let candidates = obs.topCandidates(1);
                if let Some(best) = candidates.firstObject() {
                    lines.push(best.string().to_string());
                }
            }
        }
        Ok(lines.join("\n"))
    }
}

/// Detects QR codes and barcodes in an image file using Apple Vision.
pub fn read_codes(image_path: &str) -> Result<Vec<BarcodeResult>, String> {
    if !Path::new(image_path).is_file() {
        return Err(format!("image file not found: {image_path}"));
    }
    let ns_path = NSString::from_str(image_path);
    let url = NSURL::fileURLWithPath(&ns_path);
    let opts = NSDictionary::new();
    // SAFETY: Valid file URL, empty options dictionary, and standard Vision barcode request.
    unsafe {
        let handler =
            VNImageRequestHandler::initWithURL_options(VNImageRequestHandler::alloc(), &url, &opts);
        let req = VNDetectBarcodesRequest::new();
        let base: &VNRequest = &req;
        let requests = NSArray::from_slice(&[base]);
        handler
            .performRequests_error(&requests)
            .map_err(|e| format!("Vision barcode detection failed: {e}"))?;

        let mut out = Vec::new();
        if let Some(results) = req.results() {
            for obs in results.iter() {
                let symbology = obs.symbology().to_string();
                let payload = obs.payloadStringValue().map(|s| s.to_string());
                out.push(BarcodeResult { symbology, payload });
            }
        }
        Ok(out)
    }
}
