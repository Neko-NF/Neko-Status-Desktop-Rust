use super::*;
use crate::update::Signature;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::{
    Foundation::{
        CERT_E_REVOCATION_FAILURE, CERT_E_REVOKED, CRYPT_E_NO_REVOCATION_CHECK,
        CRYPT_E_REVOCATION_OFFLINE, INVALID_HANDLE_VALUE, TRUST_E_BAD_DIGEST,
        TRUST_E_EXPLICIT_DISTRUST, TRUST_E_NOSIGNATURE,
    },
    Security::WinTrust::*,
};

pub(crate) fn signature(live: impl Fn() -> bool) -> Result<Signature, Failure> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err(Failure::Unavailable);
    }
    struct Busy;
    impl Drop for Busy {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    let _busy = Busy;
    if !live() {
        return Err(Failure::Cancelled);
    }
    let path = std::env::current_exe().map_err(|_| Failure::Storage)?;
    let _dirs = lock_local(path.parent().ok_or(Failure::Storage)?, &path)?;
    let file = open_local(&path)?;
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut subject = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let mut request = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &raw mut subject,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL
            | WTD_DISABLE_MD2_MD4
            | WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT,
        ..Default::default()
    };
    if !live() {
        return Err(Failure::Cancelled);
    }
    // SAFETY: Keep the same read-only file, path, subject, action and data
    // alive until the corresponding CLOSE, including after a failed VERIFY.
    let status = unsafe {
        let code = WinVerifyTrust(
            INVALID_HANDLE_VALUE,
            &raw mut action,
            (&raw mut request).cast(),
        );
        request.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(
            INVALID_HANDLE_VALUE,
            &raw mut action,
            (&raw mut request).cast(),
        );
        code
    };
    if !live() {
        return Err(Failure::Cancelled);
    }
    let message = match status {
        0 => "Windows 信任当前程序文件的签名。尚未核对是否由 Neko 发布。",
        TRUST_E_NOSIGNATURE => "未发现 Windows 可识别的数字签名。请通过可信渠道核对来源。",
        TRUST_E_BAD_DIGEST => "程序文件与签名不符。请暂停使用，从可信来源重新获取。",
        CERT_E_REVOKED | TRUST_E_EXPLICIT_DISTRUST => {
            "签名证书已被撤销或明确列为不受信任。请暂停使用。"
        }
        CERT_E_REVOCATION_FAILURE | CRYPT_E_NO_REVOCATION_CHECK | CRYPT_E_REVOCATION_OFFLINE => {
            "本机信息不足，无法确认签名证书是否已被撤销。"
        }
        _ => "Windows 无法确认当前程序文件的签名可信。请核对文件来源。",
    };
    Ok(Signature {
        message,
        warning: status != 0,
    })
}
