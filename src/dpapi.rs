//! Windows DPAPI encryption compatible with the Python baseline (raw DPAPI + base64).
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use std::ffi::c_void;
use std::ptr;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
};

unsafe fn dpapi(input: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    let ok = if encrypt {
        CryptProtectData(
            &in_blob,
            ptr::null(),
            ptr::null(),
            ptr::null::<c_void>(),
            ptr::null(),
            0,
            &mut out_blob,
        )
    } else {
        CryptUnprotectData(
            &in_blob,
            ptr::null_mut(),
            ptr::null(),
            ptr::null::<c_void>(),
            ptr::null(),
            0,
            &mut out_blob,
        )
    };
    if ok == 0 {
        return Err(format!(
            "DPAPI {}失败（错误 {}）",
            if encrypt { "加密" } else { "解密" },
            std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
        ));
    }
    let result = if out_blob.pbData.is_null() || out_blob.cbData == 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
    };
    LocalFree(out_blob.pbData as *mut c_void);
    Ok(result)
}

pub fn encrypt_token(token: &str) -> Result<String, String> {
    let raw = unsafe { dpapi(token.as_bytes(), true)? };
    Ok(B64.encode(raw))
}

pub fn decrypt_token(enc: &str) -> Result<String, String> {
    let raw = B64
        .decode(enc.trim())
        .map_err(|e| format!("Token 数据格式无效：{e}"))?;
    let plain = unsafe { dpapi(&raw, false)? };
    String::from_utf8(plain).map_err(|e| format!("Token 解密内容不是有效文本：{e}"))
}
