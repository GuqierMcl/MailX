//! Minimal, auditable OpenSSL CMS bridge.
//!
//! rust-openssl 0.10 does not expose configurable CMS signer digests, detached
//! finalization, or the certificate stacks inside a CMS object. Keeping those
//! calls here lets `mailx-core` retain `unsafe_code = "forbid"`.

use std::ffi::c_uint;

use foreign_types::{ForeignType, ForeignTypeRef};
use openssl::{
    cms::CmsContentInfo,
    hash::MessageDigest,
    pkey::{PKey, Private},
    stack::{Stack, StackRef},
    x509::{X509, X509Ref},
};
use openssl_sys::{BIO, CMS_ContentInfo, EVP_MD, EVP_PKEY, X509 as X509_ffi, stack_st_X509};

unsafe extern "C" {
    fn CMS_add1_signer(
        cms: *mut CMS_ContentInfo,
        certificate: *mut X509_ffi,
        key: *mut EVP_PKEY,
        digest: *const EVP_MD,
        flags: c_uint,
    ) -> *mut core::ffi::c_void;
    fn CMS_add1_cert(cms: *mut CMS_ContentInfo, certificate: *mut X509_ffi) -> c_uint;
    fn CMS_final(
        cms: *mut CMS_ContentInfo,
        data: *mut BIO,
        detached_data: *mut BIO,
        flags: c_uint,
    ) -> c_uint;
    fn CMS_get0_signers(cms: *mut CMS_ContentInfo) -> *mut stack_st_X509;
    fn CMS_get1_certs(cms: *mut CMS_ContentInfo) -> *mut stack_st_X509;
    fn BIO_new_mem_buf(data: *const core::ffi::c_void, len: c_uint) -> *mut BIO;
    fn BIO_free(bio: *mut BIO);
}

/// OpenSSL rejected the CMS operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CmsError;

fn clone_stack(raw: *mut stack_st_X509) -> Vec<X509> {
    if raw.is_null() {
        return Vec::new();
    }
    // SAFETY: OpenSSL owns the stack; only its individual reference-counted X509
    // entries are cloned, and none of them is freed by this function.
    let stack = unsafe { StackRef::<X509>::from_ptr(raw) };
    stack
        .iter()
        .filter_map(|certificate| X509::from_der(&certificate.to_der().ok()?).ok())
        .collect()
}

/// Adds a signer with an explicitly selected digest.
pub fn add_signer(
    cms: &mut CmsContentInfo,
    certificate: &X509,
    key: &PKey<Private>,
    digest: MessageDigest,
) -> Result<(), CmsError> {
    let md = openssl::md::Md::from_nid(digest.type_()).ok_or(CmsError)?;
    // SAFETY: all pointers come from live rust-openssl values; CMS owns the
    // signer object and keeps it alive with the CMS.
    let signer = unsafe {
        CMS_add1_signer(
            cms.as_ptr(),
            certificate.as_ptr(),
            key.as_ptr(),
            md.as_ptr(),
            0,
        )
    };
    if signer.is_null() {
        Err(CmsError)
    } else {
        Ok(())
    }
}

/// Adds a certificate to the CMS certificate set.
pub fn add_certificate(cms: &mut CmsContentInfo, certificate: &X509) -> Result<(), CmsError> {
    // SAFETY: both pointers are live for the duration of the call.
    if unsafe { CMS_add1_cert(cms.as_ptr(), certificate.as_ptr()) } == 0 {
        Err(CmsError)
    } else {
        Ok(())
    }
}

/// Finalizes a detached CMS signature over `content`.
pub fn finalize_detached(cms: &mut CmsContentInfo, content: &[u8]) -> Result<(), CmsError> {
    let length = c_uint::try_from(content.len()).map_err(|_| CmsError)?;
    // SAFETY: BIO_new_mem_buf copies no data, but `content` stays alive until
    // BIO_free below, and the BIO is always released before returning.
    let memory = unsafe { BIO_new_mem_buf(content.as_ptr().cast(), length) };
    if memory.is_null() {
        return Err(CmsError);
    }
    let finalized = unsafe {
        CMS_final(
            cms.as_ptr(),
            memory,
            std::ptr::null_mut(),
            openssl_sys::CMS_DETACHED,
        )
    };
    unsafe { BIO_free(memory) };
    if finalized == 1 {
        Ok(())
    } else {
        Err(CmsError)
    }
}

/// Borrows the CMS-owned signer stack and clones its certificates.
pub fn signer_certificates(cms: &mut CmsContentInfo) -> Vec<X509> {
    // SAFETY: the returned stack is owned by CMS and borrowed for this call.
    let raw = unsafe { CMS_get0_signers(cms.as_ptr()) };
    clone_stack(raw)
}

/// Returns an owned copy of the CMS certificate stack.
pub fn embedded_certificates(cms: &CmsContentInfo) -> Vec<X509> {
    // SAFETY: CMS_get1_certs transfers an owned stack to this function. We
    // DER-clone every certificate, then release that stack exactly once.
    let raw = unsafe { CMS_get1_certs(cms.as_ptr()) };
    if raw.is_null() {
        return Vec::new();
    }
    let stack = unsafe { Stack::<X509>::from_ptr(raw) };
    stack
        .iter()
        .filter_map(|certificate: &X509Ref| X509::from_der(&certificate.to_der().ok()?).ok())
        .collect()
}

/// Creates the verification stack used by `CmsContentInfo::verify`.
pub fn certificate_stack(certificates: &[X509]) -> Result<Stack<X509>, CmsError> {
    let mut stack = Stack::new().map_err(|_| CmsError)?;
    for certificate in certificates {
        stack.push(certificate.clone()).map_err(|_| CmsError)?;
    }
    Ok(stack)
}
