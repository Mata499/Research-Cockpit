#[cfg(target_os = "windows")]
mod platform {
    use std::{ffi::c_void, ptr, slice};

    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: i32 = 1168;
    const MAX_SECRET_BYTES: usize = 2048;

    #[repr(C)]
    struct FileTime {
        low_date_time: u32,
        high_date_time: u32,
    }

    #[repr(C)]
    struct CredentialW {
        flags: u32,
        credential_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: FileTime,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "Advapi32")]
    extern "system" {
        fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        fn CredReadW(
            target_name: *const u16,
            credential_type: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredDeleteW(target_name: *const u16, credential_type: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_error(action: &str) -> String {
        format!("{action}失败：{}", std::io::Error::last_os_error())
    }

    pub fn write(target: &str, username: &str, secret: &str) -> Result<(), String> {
        let mut target_name = wide(target);
        let mut user_name = wide(username);
        let mut blob = secret.as_bytes().to_vec();
        if blob.is_empty() {
            return Err("凭据内容不能为空".into());
        }
        if blob.len() > MAX_SECRET_BYTES {
            return Err("凭据内容过长".into());
        }
        let credential = CredentialW {
            flags: 0,
            credential_type: CRED_TYPE_GENERIC,
            target_name: target_name.as_mut_ptr(),
            comment: ptr::null_mut(),
            last_written: FileTime {
                low_date_time: 0,
                high_date_time: 0,
            },
            credential_blob_size: blob.len() as u32,
            credential_blob: blob.as_mut_ptr(),
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: ptr::null_mut(),
            target_alias: ptr::null_mut(),
            user_name: user_name.as_mut_ptr(),
        };
        let success = unsafe { CredWriteW(&credential, 0) };
        if success == 0 {
            Err(last_error("写入 Windows 凭据管理器"))
        } else {
            Ok(())
        }
    }

    pub fn read(target: &str) -> Result<Option<String>, String> {
        let target_name = wide(target);
        let mut credential: *mut CredentialW = ptr::null_mut();
        let success =
            unsafe { CredReadW(target_name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
        if success == 0 {
            let error = std::io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NOT_FOUND) {
                Ok(None)
            } else {
                Err(format!("读取 Windows 凭据管理器失败：{error}"))
            };
        }
        if credential.is_null() {
            return Err("Windows 凭据管理器返回了空凭据".into());
        }
        let result = unsafe {
            let item = &*credential;
            let bytes = if item.credential_blob_size == 0 || item.credential_blob.is_null() {
                Vec::new()
            } else {
                slice::from_raw_parts(item.credential_blob, item.credential_blob_size as usize)
                    .to_vec()
            };
            CredFree(credential.cast::<c_void>());
            bytes
        };
        String::from_utf8(result)
            .map(Some)
            .map_err(|_| "Windows 凭据内容不是有效的 UTF-8".into())
    }

    pub fn delete(target: &str) -> Result<(), String> {
        let target_name = wide(target);
        let success = unsafe { CredDeleteW(target_name.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if success != 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_FOUND) {
            Ok(())
        } else {
            Err(format!("删除 Windows 凭据失败：{error}"))
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    pub fn write(_target: &str, _username: &str, _secret: &str) -> Result<(), String> {
        Err("安全凭据存储目前仅支持 Windows".into())
    }

    pub fn read(_target: &str) -> Result<Option<String>, String> {
        Err("安全凭据存储目前仅支持 Windows".into())
    }

    pub fn delete(_target: &str) -> Result<(), String> {
        Err("安全凭据存储目前仅支持 Windows".into())
    }
}

pub fn credential_target(account_id: &str) -> String {
    format!("GResearchCockpit/mail/{account_id}")
}

pub fn write(target: &str, username: &str, secret: &str) -> Result<(), String> {
    platform::write(target, username, secret)
}

pub fn read(target: &str) -> Result<Option<String>, String> {
    platform::read(target)
}

pub fn delete(target: &str) -> Result<(), String> {
    platform::delete(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_target_is_account_scoped() {
        assert_eq!(
            credential_target("account-123"),
            "GResearchCockpit/mail/account-123"
        );
    }
}
