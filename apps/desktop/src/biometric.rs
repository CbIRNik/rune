//! Native OS biometric unlock (macOS Touch ID via `LocalAuthentication` + Keychain).
//!
//! Security model:
//! - The local device password is verified against the profile's Argon2id `WrappedKeySlot`,
//!   confirmed via hardware biometric prompt (`LAPolicyDeviceOwnerAuthenticationWithBiometrics`),
//!   and stored strictly in the OS Login Keychain (`dev.rune.app.biometric`).
//! - On unlock, the Keychain secret is fetched into a `Zeroizing<String>` inside Rust and
//!   passed directly to `DaemonEngine::unlock_profile` — it is NEVER returned to the WebView JS.

use std::{
    collections::HashSet,
    future::Future,
    pin::Pin,
    sync::{Arc, OnceLock},
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rune_daemon::{
    engine::DaemonEngine,
    ipc::{IpcState, attach_cors_headers, cors_preflight_handler},
    profile::ProfileUnlockResult,
};
use rune_proto::DaemonEvent;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, broadcast};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_void;
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::{
        msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_foundation::NSString;
    use zeroize::Zeroizing;

    const KEYCHAIN_SERVICE: &str = "dev.rune.app.biometric";
    const LA_POLICY_BIOMETRICS: isize = 1; // LAPolicyDeviceOwnerAuthenticationWithBiometrics
    const ERR_SEC_SUCCESS: i32 = 0;
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    const ERR_SEC_MISSING_ENTITLEMENT: i32 = -34018;
    const K_SEC_ACCESS_CONTROL_BIOMETRY_CURRENT_SET: usize = 1 << 3;

    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: [u8; 0];
        static kCFTypeDictionaryValueCallBacks: [u8; 0];
        fn CFRelease(cf: *const c_void);
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: u8,
        ) -> *const c_void;
        fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
        fn CFDataGetLength(the_data: *const c_void) -> isize;
        fn CFDataGetBytePtr(the_data: *const c_void) -> *const u8;
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: *const c_void;
        static kSecClassGenericPassword: *const c_void;
        static kSecAttrService: *const c_void;
        static kSecAttrAccount: *const c_void;
        static kSecAttrAccessControl: *const c_void;
        static kSecAttrAccessibleWhenUnlockedThisDeviceOnly: *const c_void;
        static kSecUseDataProtectionKeychain: *const c_void;
        static kSecUseOperationPrompt: *const c_void;
        static kSecValueData: *const c_void;
        static kSecReturnData: *const c_void;
        static kSecMatchLimit: *const c_void;
        static kSecMatchLimitOne: *const c_void;

        fn SecAccessControlCreateWithFlags(
            allocator: *const c_void,
            protection: *const c_void,
            flags: usize,
            error: *mut *const c_void,
        ) -> *const c_void;
        fn SecItemAdd(attributes: *const c_void, result: *mut *const c_void) -> i32;
        fn SecItemCopyMatching(query: *const c_void, result: *mut *const c_void) -> i32;
        fn SecItemDelete(query: *const c_void) -> i32;

        fn SecKeychainAddGenericPassword(
            keychain: *const c_void,
            service_name_length: u32,
            service_name: *const u8,
            account_name_length: u32,
            account_name: *const u8,
            password_length: u32,
            password_data: *const c_void,
            item_ref: *mut *mut c_void,
        ) -> i32;

        fn SecKeychainFindGenericPassword(
            keychain_or_array: *const c_void,
            service_name_length: u32,
            service_name: *const u8,
            account_name_length: u32,
            account_name: *const u8,
            password_length: *mut u32,
            password_data: *mut *mut c_void,
            item_ref: *mut *mut c_void,
        ) -> i32;

        fn SecKeychainItemModifyContent(
            item_ref: *mut c_void,
            attr_list: *const c_void,
            length: u32,
            data: *const c_void,
        ) -> i32;

        fn SecKeychainItemFreeContent(attr_list: *mut c_void, data: *mut c_void) -> i32;

        fn SecKeychainItemDelete(item_ref: *mut c_void) -> i32;
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    unsafe fn make_cf_string(s: &str) -> *const c_void {
        unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                s.as_ptr(),
                s.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        }
    }

    /// Tries to store `secret` in macOS Data Protection Keychain with `BiometryCurrentSet`
    /// hardware access control (Secure Enclave-gated, `WhenUnlockedThisDeviceOnly`).
    /// Returns `Ok(true)` if stored in Data Protection Keychain, `Ok(false)` if unsigned dev build
    /// lacks the Keychain entitlement (`errSecMissingEntitlement`), or `Err` on hard failure.
    fn dp_keychain_set(account: &str, secret: &str) -> Result<bool, String> {
        unsafe {
            let cf_svc = make_cf_string(KEYCHAIN_SERVICE);
            let cf_acc = make_cf_string(account);
            if cf_svc.is_null() || cf_acc.is_null() {
                if !cf_svc.is_null() {
                    CFRelease(cf_svc);
                }
                if !cf_acc.is_null() {
                    CFRelease(cf_acc);
                }
                return Ok(false);
            }

            // Delete any prior Data Protection item for this profile first.
            let del_keys = [kSecClass, kSecAttrService, kSecAttrAccount, kSecUseDataProtectionKeychain];
            let del_vals = [kSecClassGenericPassword, cf_svc, cf_acc, kCFBooleanTrue];
            let del_q = CFDictionaryCreate(
                std::ptr::null(),
                del_keys.as_ptr(),
                del_vals.as_ptr(),
                del_keys.len() as isize,
                (&raw const kCFTypeDictionaryKeyCallBacks).cast(),
                (&raw const kCFTypeDictionaryValueCallBacks).cast(),
            );
            if !del_q.is_null() {
                let del_st = SecItemDelete(del_q);
                CFRelease(del_q);
                if del_st == ERR_SEC_MISSING_ENTITLEMENT {
                    CFRelease(cf_svc);
                    CFRelease(cf_acc);
                    return Ok(false);
                }
            }

            let mut ac_err: *const c_void = std::ptr::null();
            let ac = SecAccessControlCreateWithFlags(
                std::ptr::null(),
                kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
                K_SEC_ACCESS_CONTROL_BIOMETRY_CURRENT_SET,
                &mut ac_err,
            );
            if !ac_err.is_null() {
                CFRelease(ac_err);
            }
            if ac.is_null() {
                CFRelease(cf_svc);
                CFRelease(cf_acc);
                return Ok(false);
            }

            let cf_data = CFDataCreate(std::ptr::null(), secret.as_ptr(), secret.len() as isize);
            if cf_data.is_null() {
                CFRelease(ac);
                CFRelease(cf_svc);
                CFRelease(cf_acc);
                return Ok(false);
            }

            let add_keys = [
                kSecClass,
                kSecAttrService,
                kSecAttrAccount,
                kSecUseDataProtectionKeychain,
                kSecAttrAccessControl,
                kSecValueData,
            ];
            let add_vals = [
                kSecClassGenericPassword,
                cf_svc,
                cf_acc,
                kCFBooleanTrue,
                ac,
                cf_data,
            ];
            let add_q = CFDictionaryCreate(
                std::ptr::null(),
                add_keys.as_ptr(),
                add_vals.as_ptr(),
                add_keys.len() as isize,
                (&raw const kCFTypeDictionaryKeyCallBacks).cast(),
                (&raw const kCFTypeDictionaryValueCallBacks).cast(),
            );
            let status = if !add_q.is_null() {
                let st = SecItemAdd(add_q, std::ptr::null_mut());
                CFRelease(add_q);
                st
            } else {
                ERR_SEC_MISSING_ENTITLEMENT
            };
            CFRelease(cf_data);
            CFRelease(ac);
            CFRelease(cf_svc);
            CFRelease(cf_acc);

            if status == ERR_SEC_SUCCESS {
                Ok(true)
            } else if status == ERR_SEC_MISSING_ENTITLEMENT {
                Ok(false)
            } else {
                Err(format!(
                    "macOS Data Protection Keychain save failed (OSStatus {status})"
                ))
            }
        }
    }

    fn dp_keychain_get(account: &str, prompt: &str) -> Result<Option<Zeroizing<String>>, String> {
        unsafe {
            let cf_svc = make_cf_string(KEYCHAIN_SERVICE);
            let cf_acc = make_cf_string(account);
            let cf_prompt = make_cf_string(prompt);
            if cf_svc.is_null() || cf_acc.is_null() || cf_prompt.is_null() {
                if !cf_svc.is_null() {
                    CFRelease(cf_svc);
                }
                if !cf_acc.is_null() {
                    CFRelease(cf_acc);
                }
                if !cf_prompt.is_null() {
                    CFRelease(cf_prompt);
                }
                return Ok(None);
            }
            let keys = [
                kSecClass,
                kSecAttrService,
                kSecAttrAccount,
                kSecUseDataProtectionKeychain,
                kSecUseOperationPrompt,
                kSecReturnData,
                kSecMatchLimit,
            ];
            let vals = [
                kSecClassGenericPassword,
                cf_svc,
                cf_acc,
                kCFBooleanTrue,
                cf_prompt,
                kCFBooleanTrue,
                kSecMatchLimitOne,
            ];
            let q = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                keys.len() as isize,
                (&raw const kCFTypeDictionaryKeyCallBacks).cast(),
                (&raw const kCFTypeDictionaryValueCallBacks).cast(),
            );
            let mut result_cf: *const c_void = std::ptr::null();
            let status = if !q.is_null() {
                let st = SecItemCopyMatching(q, &mut result_cf);
                CFRelease(q);
                st
            } else {
                ERR_SEC_MISSING_ENTITLEMENT
            };
            CFRelease(cf_prompt);
            CFRelease(cf_svc);
            CFRelease(cf_acc);

            if status == ERR_SEC_SUCCESS && !result_cf.is_null() {
                let len = CFDataGetLength(result_cf).max(0) as usize;
                let ptr = CFDataGetBytePtr(result_cf);
                let mut owned = if ptr.is_null() || len == 0 {
                    Zeroizing::new(Vec::new())
                } else {
                    Zeroizing::new(std::slice::from_raw_parts(ptr, len).to_vec())
                };
                CFRelease(result_cf);
                let text = String::from_utf8(std::mem::take(&mut *owned))
                    .map_err(|_| "Corrupted UTF-8 key in Data Protection Keychain".to_string())?;
                return Ok(Some(Zeroizing::new(text)));
            }
            if !result_cf.is_null() {
                CFRelease(result_cf);
            }
            if status == ERR_SEC_ITEM_NOT_FOUND || status == ERR_SEC_MISSING_ENTITLEMENT {
                Ok(None)
            } else {
                Err(format!(
                    "macOS Data Protection Keychain read failed (OSStatus {status})"
                ))
            }
        }
    }

    fn dp_keychain_delete(account: &str) {
        unsafe {
            let cf_svc = make_cf_string(KEYCHAIN_SERVICE);
            let cf_acc = make_cf_string(account);
            if cf_svc.is_null() || cf_acc.is_null() {
                if !cf_svc.is_null() {
                    CFRelease(cf_svc);
                }
                if !cf_acc.is_null() {
                    CFRelease(cf_acc);
                }
                return;
            }
            let keys = [
                kSecClass,
                kSecAttrService,
                kSecAttrAccount,
                kSecUseDataProtectionKeychain,
            ];
            let vals = [kSecClassGenericPassword, cf_svc, cf_acc, kCFBooleanTrue];
            let q = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                keys.len() as isize,
                (&raw const kCFTypeDictionaryKeyCallBacks).cast(),
                (&raw const kCFTypeDictionaryValueCallBacks).cast(),
            );
            if !q.is_null() {
                let _ = SecItemDelete(q);
                CFRelease(q);
            }
            CFRelease(cf_svc);
            CFRelease(cf_acc);
        }
    }

    pub fn biometric_capabilities() -> (bool, &'static str) {
        let Some(cls) = AnyClass::get(c"LAContext") else {
            return (false, "Touch ID");
        };
        unsafe {
            let ctx: Option<Retained<AnyObject>> = msg_send![cls, new];
            let Some(ctx) = ctx else {
                return (false, "Touch ID");
            };
            let mut err: *mut AnyObject = std::ptr::null_mut();
            let can_eval: Bool = msg_send![
                &*ctx,
                canEvaluatePolicy: LA_POLICY_BIOMETRICS,
                error: &mut err
            ];
            if !can_eval.as_bool() {
                return (false, "Touch ID");
            }
            let biometry_type: isize = msg_send![&*ctx, biometryType];
            let label = match biometry_type {
                2 => "Face ID",
                4 => "Optic ID",
                _ => "Touch ID",
            };
            (true, label)
        }
    }

    pub fn evaluate_biometric(reason: &str) -> Result<(), String> {
        let Some(cls) = AnyClass::get(c"LAContext") else {
            return Err("LocalAuthentication is unavailable on this macOS build".into());
        };
        let ctx: Retained<AnyObject> = unsafe {
            let obj: Option<Retained<AnyObject>> = msg_send![cls, new];
            obj.ok_or_else(|| "Failed to create LAContext".to_string())?
        };

        let mut check_err: *mut AnyObject = std::ptr::null_mut();
        let can_eval: Bool = unsafe {
            msg_send![
                &*ctx,
                canEvaluatePolicy: LA_POLICY_BIOMETRICS,
                error: &mut check_err
            ]
        };
        if !can_eval.as_bool() {
            return Err("Touch ID is unavailable or not configured on this Mac".into());
        }

        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        let tx_cell = Mutex::new(Some(tx));
        let reply = RcBlock::new(move |success: Bool, err: *mut AnyObject| {
            let outcome = if success.as_bool() {
                Ok(())
            } else if !err.is_null() {
                let desc: Option<Retained<NSString>> =
                    unsafe { msg_send![err, localizedDescription] };
                Err(desc
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "Touch ID authentication cancelled".into()))
            } else {
                Err("Touch ID authentication cancelled".into())
            };
            if let Ok(mut guard) = tx_cell.lock()
                && let Some(sender) = guard.take()
            {
                let _ = sender.send(outcome);
            }
        });

        let ns_reason = NSString::from_str(reason);
        unsafe {
            let _: () = msg_send![
                &*ctx,
                evaluatePolicy: LA_POLICY_BIOMETRICS,
                localizedReason: &*ns_reason,
                reply: &*reply
            ];
        }

        rx.recv_timeout(Duration::from_secs(60))
            .map_err(|_| "Touch ID timed out".to_string())?
    }

    pub fn keychain_set(account: &str, secret: &str) -> Result<(), String> {
        // Prefer hardware-gated macOS Data Protection Keychain (`BiometryCurrentSet`);
        // fall back to Login Keychain ONLY on unsigned dev binaries lacking entitlements.
        if dp_keychain_set(account, secret)? {
            // Remove any legacy Login Keychain duplicate if previously enrolled on older build.
            legacy_keychain_delete(account);
            return Ok(());
        }
        let svc = KEYCHAIN_SERVICE.as_bytes();
        let acc = account.as_bytes();
        let pw = secret.as_bytes();
        unsafe {
            let mut item_ref: *mut c_void = std::ptr::null_mut();
            let find_status = SecKeychainFindGenericPassword(
                std::ptr::null(),
                svc.len() as u32,
                svc.as_ptr(),
                acc.len() as u32,
                acc.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut item_ref,
            );
            if find_status == ERR_SEC_SUCCESS && !item_ref.is_null() {
                let mod_status = SecKeychainItemModifyContent(
                    item_ref,
                    std::ptr::null(),
                    pw.len() as u32,
                    pw.as_ptr().cast(),
                );
                CFRelease(item_ref.cast());
                if mod_status == ERR_SEC_SUCCESS {
                    return Ok(());
                }
                return Err(format!("macOS Keychain update failed (OSStatus {mod_status})"));
            }

            let add_status = SecKeychainAddGenericPassword(
                std::ptr::null(),
                svc.len() as u32,
                svc.as_ptr(),
                acc.len() as u32,
                acc.as_ptr(),
                pw.len() as u32,
                pw.as_ptr().cast(),
                std::ptr::null_mut(),
            );
            if add_status == ERR_SEC_SUCCESS {
                Ok(())
            } else {
                Err(format!("macOS Keychain save failed (OSStatus {add_status})"))
            }
        }
    }

    /// Performs a SINGLE biometric authentication and returns the enrolled secret:
    /// - Signed builds (Data Protection Keychain + `BiometryCurrentSet`): `SecItemCopyMatching`
    ///   triggers the hardware Touch ID prompt directly with `prompt` (zero double-prompt!).
    /// - Unsigned dev builds (legacy Login Keychain fallback): calls `evaluate_biometric` first
    ///   and then reads the legacy Keychain item.
    pub fn authenticate_and_get_keychain(
        account: &str,
        prompt: &str,
    ) -> Result<Zeroizing<String>, String> {
        if let Some(secret) = dp_keychain_get(account, prompt)? {
            return Ok(secret);
        }
        evaluate_biometric(prompt)?;
        let svc = KEYCHAIN_SERVICE.as_bytes();
        let acc = account.as_bytes();
        unsafe {
            let mut pw_len: u32 = 0;
            let mut pw_ptr: *mut c_void = std::ptr::null_mut();
            let mut item_ref: *mut c_void = std::ptr::null_mut();
            let status = SecKeychainFindGenericPassword(
                std::ptr::null(),
                svc.len() as u32,
                svc.as_ptr(),
                acc.len() as u32,
                acc.as_ptr(),
                &mut pw_len,
                &mut pw_ptr,
                &mut item_ref,
            );
            if !item_ref.is_null() {
                CFRelease(item_ref.cast());
            }
            if status == ERR_SEC_ITEM_NOT_FOUND {
                return Err("Biometric key not found in macOS Keychain — re-enable Touch ID in Settings".into());
            }
            if status != ERR_SEC_SUCCESS || pw_ptr.is_null() {
                return Err(format!("macOS Keychain read failed (OSStatus {status})"));
            }
            let raw_bytes = std::slice::from_raw_parts(pw_ptr.cast::<u8>(), pw_len as usize);
            let mut owned = Zeroizing::new(raw_bytes.to_vec());
            let _ = SecKeychainItemFreeContent(std::ptr::null_mut(), pw_ptr);
            let text = String::from_utf8(std::mem::take(&mut *owned))
                .map_err(|_| "Corrupted UTF-8 key in macOS Keychain".to_string())?;
            Ok(Zeroizing::new(text))
        }
    }

    fn legacy_keychain_delete(account: &str) {
        let svc = KEYCHAIN_SERVICE.as_bytes();
        let acc = account.as_bytes();
        unsafe {
            let mut item_ref: *mut c_void = std::ptr::null_mut();
            let status = SecKeychainFindGenericPassword(
                std::ptr::null(),
                svc.len() as u32,
                svc.as_ptr(),
                acc.len() as u32,
                acc.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut item_ref,
            );
            if status == ERR_SEC_SUCCESS && !item_ref.is_null() {
                let _ = SecKeychainItemDelete(item_ref);
                CFRelease(item_ref.cast());
            }
        }
    }

    pub fn keychain_delete(account: &str) {
        dp_keychain_delete(account);
        legacy_keychain_delete(account);
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use zeroize::Zeroizing;

    pub fn biometric_capabilities() -> (bool, &'static str) {
        (false, "Biometrics")
    }

    pub fn evaluate_biometric(_reason: &str) -> Result<(), String> {
        Err("Biometric unlock is not supported on this platform".into())
    }

    pub fn keychain_set(_account: &str, _secret: &str) -> Result<(), String> {
        Err("OS Keychain biometric storage is not supported on this platform".into())
    }

    pub fn authenticate_and_get_keychain(
        _account: &str,
        _prompt: &str,
    ) -> Result<Zeroizing<String>, String> {
        Err("OS Keychain biometric storage is not supported on this platform".into())
    }

    pub fn keychain_delete(_account: &str) {}
}

#[derive(Deserialize)]
struct StatusQuery {
    profile_id: Option<String>,
}

#[derive(Serialize)]
struct BiometricStatusResp {
    supported: bool,
    enrolled: bool,
    label: &'static str,
}

#[derive(Deserialize)]
struct EnrollReq {
    profile_id: String,
    password: String,
}

#[derive(Deserialize)]
struct ProfileIdReq {
    profile_id: String,
}

#[derive(Deserialize)]
struct DisableReq {
    profile_id: String,
    #[serde(default)]
    password: Option<String>,
}

#[derive(Serialize)]
struct BasicResultResp {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
struct UnlockResultResp {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rune_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

async fn status_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Query(q): Query<StatusQuery>,
) -> Response {
    let origin = match state.verify_http_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let (supported, label) = platform::biometric_capabilities();
    let enrolled = if supported
        && let Some(raw_id) = q.profile_id.as_deref()
        && let Ok(pid) = Uuid::parse_str(raw_id)
    {
        state
            .engine()
            .lock()
            .await
            .is_biometric_enabled(pid)
            .await
            .unwrap_or(false)
    } else {
        false
    };
    attach_cors_headers(
        Json(BiometricStatusResp {
            supported,
            enrolled,
            label,
        })
        .into_response(),
        origin,
    )
}

async fn enroll_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<EnrollReq>,
) -> Response {
    let origin = match state.verify_http_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let password = Zeroizing::new(req.password);
    let Ok(pid) = Uuid::parse_str(&req.profile_id) else {
        return attach_cors_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(BasicResultResp {
                    ok: false,
                    error: Some("Invalid profile_id".into()),
                }),
            )
                .into_response(),
            origin,
        );
    };

    let (supported, _) = platform::biometric_capabilities();
    if !supported {
        return attach_cors_headers(
            Json(BasicResultResp {
                ok: false,
                error: Some("Touch ID is not available on this device".into()),
            })
            .into_response(),
            origin,
        );
    }

    let valid_pw = {
        let mut eng = state.engine().lock().await;
        eng.verify_profile_password(pid, &password)
            .await
            .unwrap_or(false)
    };
    if !valid_pw {
        let still_enrolled = state
            .engine()
            .lock()
            .await
            .is_biometric_enabled(pid)
            .await
            .unwrap_or(false);
        if !still_enrolled {
            forget_enrolled_profile(pid);
            delete_keychain_entry(pid).await;
        }
        return attach_cors_headers(
            Json(BasicResultResp {
                ok: false,
                error: Some("Неверный локальный пароль устройства".into()),
            })
            .into_response(),
            origin,
        );
    }

    let auth_res = tokio::task::spawn_blocking(|| {
        platform::evaluate_biometric("Включить вход в Rune по Touch ID")
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));

    if let Err(err) = auth_res {
        return attach_cors_headers(
            Json(BasicResultResp {
                ok: false,
                error: Some(err),
            })
            .into_response(),
            origin,
        );
    }

    // Re-verify password & profile existence AFTER the potentially 60s biometric prompt to close TOCTOU!
    let still_valid = {
        let mut eng = state.engine().lock().await;
        eng.verify_profile_password(pid, &password)
            .await
            .unwrap_or(false)
    };
    if !still_valid {
        let still_enrolled = state
            .engine()
            .lock()
            .await
            .is_biometric_enabled(pid)
            .await
            .unwrap_or(false);
        if !still_enrolled {
            forget_enrolled_profile(pid);
            delete_keychain_entry(pid).await;
        }
        return attach_cors_headers(
            Json(BasicResultResp {
                ok: false,
                error: Some("Состояние профиля изменилось во время подтверждения Touch ID".into()),
            })
            .into_response(),
            origin,
        );
    }

    let account_key = pid.to_string();
    let ak_set = account_key.clone();
    let pw_set = Zeroizing::new((*password).clone());
    let set_res = tokio::task::spawn_blocking(move || platform::keychain_set(&ak_set, &pw_set))
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    if let Err(err) = set_res {
        return attach_cors_headers(
            Json(BasicResultResp {
                ok: false,
                error: Some(err),
            })
            .into_response(),
            origin,
        );
    }

    let db_res = state
        .engine()
        .lock()
        .await
        .set_biometric_enabled(pid, true)
        .await;
    if let Err(err) = db_res {
        let ak_del = account_key.clone();
        let _ = tokio::task::spawn_blocking(move || platform::keychain_delete(&ak_del)).await;
        return attach_cors_headers(
            Json(BasicResultResp {
                ok: false,
                error: Some(err.to_string()),
            })
            .into_response(),
            origin,
        );
    }
    remember_enrolled_profile(pid);

    attach_cors_headers(
        Json(BasicResultResp {
            ok: true,
            error: None,
        })
        .into_response(),
        origin,
    )
}

static ENROLLED_PROFILES: OnceLock<std::sync::Mutex<HashSet<Uuid>>> = OnceLock::new();

fn remember_enrolled_profile(pid: Uuid) {
    let set = ENROLLED_PROFILES.get_or_init(|| std::sync::Mutex::new(HashSet::new()));
    if let Ok(mut guard) = set.lock() {
        guard.insert(pid);
    }
}

fn forget_enrolled_profile(pid: Uuid) {
    if let Some(set) = ENROLLED_PROFILES.get()
        && let Ok(mut guard) = set.lock()
    {
        guard.remove(&pid);
    }
}

fn snapshot_enrolled_profiles() -> Vec<Uuid> {
    let Some(set) = ENROLLED_PROFILES.get() else {
        return Vec::new();
    };
    set.lock()
        .map(|g| g.iter().copied().collect())
        .unwrap_or_default()
}

/// Deletes the OS Keychain biometric entry for `profile_id` on a blocking thread pool.
pub async fn delete_keychain_entry(profile_id: Uuid) {
    let ak = profile_id.to_string();
    let _ = tokio::task::spawn_blocking(move || platform::keychain_delete(&ak)).await;
}

/// Subscribes to daemon lifecycle events and automatically purges OS Keychain biometric entries
/// whenever a profile is deleted (`LocalProfileDeleted`) or wiped (`AccountWiped` — via duress,
/// max wrong password attempts, local/global deletion, or remote `AccountTombstone`).
/// Seeds existing profile & biometric enrollment state BEFORE spawning to eliminate cold-boot races.
pub async fn spawn_biometric_wipe_cleanup(
    engine: Arc<Mutex<DaemonEngine>>,
    events_rx: broadcast::Receiver<DaemonEvent>,
) -> tokio::task::JoinHandle<()> {
    spawn_biometric_wipe_cleanup_with(engine, events_rx, |pid| {
        Box::pin(delete_keychain_entry(pid))
    })
    .await
}

async fn spawn_biometric_wipe_cleanup_with<F>(
    engine: Arc<Mutex<DaemonEngine>>,
    mut events_rx: broadcast::Receiver<DaemonEvent>,
    on_delete: F,
) -> tokio::task::JoinHandle<()>
where
    F: Fn(Uuid) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync + 'static,
{
    let (mut known_all_profiles, mut known_biometric_profiles): (HashSet<Uuid>, HashSet<Uuid>) = {
        let eng = engine.lock().await;
        let all = eng
            .list_all_profile_ids()
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        let bio = eng
            .list_biometric_enabled_profile_ids()
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        (all, bio)
    };

    tokio::spawn(async move {
        loop {
            match events_rx.recv().await {
                Ok(DaemonEvent::LocalProfileDeleted { profile_id }) => {
                    known_all_profiles.remove(&profile_id);
                    known_biometric_profiles.remove(&profile_id);
                    forget_enrolled_profile(profile_id);
                    on_delete(profile_id).await;
                }
                Ok(DaemonEvent::AccountCreated { profile_id, .. })
                | Ok(DaemonEvent::ProfileUnlocked { profile_id, .. }) => {
                    known_all_profiles.insert(profile_id);
                    let bio_on = {
                        let eng = engine.lock().await;
                        eng.is_biometric_enabled(profile_id).await.unwrap_or(false)
                    };
                    if bio_on {
                        known_biometric_profiles.insert(profile_id);
                    }
                }
                Ok(DaemonEvent::LocalProfiles { profiles }) => {
                    for p in profiles {
                        known_all_profiles.insert(p.profile_id);
                    }
                }
                Ok(DaemonEvent::AccountWiped { .. })
                | Err(broadcast::error::RecvError::Lagged(_)) => {
                    for pid in snapshot_enrolled_profiles() {
                        known_all_profiles.insert(pid);
                        known_biometric_profiles.insert(pid);
                    }
                    let (remaining_all, remaining_biometric): (HashSet<Uuid>, HashSet<Uuid>) = {
                        let eng = engine.lock().await;
                        let all = eng
                            .list_all_profile_ids()
                            .await
                            .unwrap_or_default()
                            .into_iter()
                            .collect();
                        let bio = eng
                            .list_biometric_enabled_profile_ids()
                            .await
                            .unwrap_or_default()
                            .into_iter()
                            .collect();
                        (all, bio)
                    };
                    // Purge Keychain entries BOTH for completely removed profiles AND for profiles
                    // whose `biometric_enabled` flag was scrubbed to 0 by a selective duress/max-attempts wipe!
                    let mut to_purge: HashSet<Uuid> = known_all_profiles
                        .difference(&remaining_all)
                        .copied()
                        .collect();
                    for pid in known_biometric_profiles.difference(&remaining_biometric) {
                        to_purge.insert(*pid);
                    }
                    for pid in to_purge {
                        forget_enrolled_profile(pid);
                        on_delete(pid).await;
                    }
                    known_all_profiles = remaining_all;
                    known_biometric_profiles = remaining_biometric;
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

async fn disable_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<DisableReq>,
) -> Response {
    let origin = match state.verify_http_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let Ok(pid) = Uuid::parse_str(&req.profile_id) else {
        return attach_cors_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(BasicResultResp {
                    ok: false,
                    error: Some("Invalid profile_id".into()),
                }),
            )
                .into_response(),
            origin,
        );
    };

    // Authorization guard: ONLY allow disabling biometrics if `pid` is the currently active
    // unlocked profile session OR the caller proves ownership via `verify_profile_password`.
    let is_active_session = {
        let eng = state.engine().lock().await;
        eng.profiles()
            .active_session()
            .is_some_and(|s| s.profile_id == pid)
    };

    if !is_active_session {
        let Some(raw_pw) = req.password else {
            return attach_cors_headers(
                (
                    StatusCode::FORBIDDEN,
                    Json(BasicResultResp {
                        ok: false,
                        error: Some(
                            "Для отключения Touch ID профиль должен быть разблокирован или подтверждён паролем"
                                .into(),
                        ),
                    }),
                )
                    .into_response(),
                origin,
            );
        };
        let password = Zeroizing::new(raw_pw);
        let valid_pw = {
            let mut eng = state.engine().lock().await;
            eng.verify_profile_password(pid, &password)
                .await
                .unwrap_or(false)
        };
        drop(password);
        if !valid_pw {
            // If `verify_profile_password` triggered a duress/max-attempts wipe (either full delete
            // OR selective wipe which clears `biometric_enabled = 0`), purge the Keychain entry now.
            let still_enrolled = {
                let eng = state.engine().lock().await;
                eng.is_biometric_enabled(pid).await.unwrap_or(false)
            };
            if !still_enrolled {
                forget_enrolled_profile(pid);
                delete_keychain_entry(pid).await;
            }
            return attach_cors_headers(
                (
                    StatusCode::FORBIDDEN,
                    Json(BasicResultResp {
                        ok: false,
                        error: Some("Неверный локальный пароль устройства".into()),
                    }),
                )
                    .into_response(),
                origin,
            );
        }
    }

    forget_enrolled_profile(pid);
    delete_keychain_entry(pid).await;
    let _ = state
        .engine()
        .lock()
        .await
        .set_biometric_enabled(pid, false)
        .await;
    attach_cors_headers(
        Json(BasicResultResp {
            ok: true,
            error: None,
        })
        .into_response(),
        origin,
    )
}

async fn unlock_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<ProfileIdReq>,
) -> Response {
    let origin = match state.verify_http_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    let Ok(pid) = Uuid::parse_str(&req.profile_id) else {
        return attach_cors_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(UnlockResultResp {
                    ok: false,
                    profile_id: None,
                    rune_id: None,
                    error: Some("Invalid profile_id".into()),
                }),
            )
                .into_response(),
            origin,
        );
    };

    let enabled = state
        .engine()
        .lock()
        .await
        .is_biometric_enabled(pid)
        .await
        .unwrap_or(false);
    if !enabled {
        return attach_cors_headers(
            Json(UnlockResultResp {
                ok: false,
                profile_id: None,
                rune_id: None,
                error: Some("Touch ID не включён для этого профиля".into()),
            })
            .into_response(),
            origin,
        );
    }

    let account_key = pid.to_string();
    let ak_get = account_key.clone();
    let pw_res = tokio::task::spawn_blocking(move || {
        platform::authenticate_and_get_keychain(&ak_get, "Разблокировать профиль Rune")
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    let password = match pw_res {
        Ok(pw) => pw,
        Err(err) => {
            return attach_cors_headers(
                Json(UnlockResultResp {
                    ok: false,
                    profile_id: None,
                    rune_id: None,
                    error: Some(err),
                })
                .into_response(),
                origin,
            );
        }
    };

    // Re-verify `is_biometric_enabled` AFTER the Touch ID prompt (which can stay open up to 60s!)
    // inside the same `DaemonEngine` lock before unlocking — closes the 60s TOCTOU window!
    let unlock_res = {
        let mut eng = state.engine().lock().await;
        if !eng.is_biometric_enabled(pid).await.unwrap_or(false) {
            drop(eng);
            drop(password);
            forget_enrolled_profile(pid);
            let ak_del = account_key.clone();
            let _ = tokio::task::spawn_blocking(move || platform::keychain_delete(&ak_del)).await;
            return attach_cors_headers(
                Json(UnlockResultResp {
                    ok: false,
                    profile_id: None,
                    rune_id: None,
                    error: Some("Touch ID был отключён или профиль сброшен".into()),
                })
                .into_response(),
                origin,
            );
        }
        eng.unlock_profile(Some(pid), &password).await
    };
    drop(password);

    let resp = match unlock_res {
        Ok(ProfileUnlockResult::Unlocked {
            profile_id,
            rune_id,
            ..
        }) => UnlockResultResp {
            ok: true,
            profile_id: Some(profile_id.to_string()),
            rune_id: Some(rune_id.to_hex()),
            error: None,
        },
        Ok(ProfileUnlockResult::InvalidPassword { .. }) => {
            // Password changed outside Touch ID — clear stale Keychain entry cleanly.
            forget_enrolled_profile(pid);
            let ak_del = account_key.clone();
            let _ = tokio::task::spawn_blocking(move || platform::keychain_delete(&ak_del)).await;
            let _ = state
                .engine()
                .lock()
                .await
                .set_biometric_enabled(pid, false)
                .await;
            UnlockResultResp {
                ok: false,
                profile_id: None,
                rune_id: None,
                error: Some(
                    "Пароль профиля изменился — войдите по паролю и включите Touch ID заново"
                        .into(),
                ),
            }
        }
        Ok(ProfileUnlockResult::DuressWiped { .. })
        | Ok(ProfileUnlockResult::MaxAttemptsWiped { .. }) => {
            forget_enrolled_profile(pid);
            let ak_del = account_key.clone();
            let _ = tokio::task::spawn_blocking(move || platform::keychain_delete(&ak_del)).await;
            UnlockResultResp {
                ok: false,
                profile_id: None,
                rune_id: None,
                error: Some("Профиль был сброшен политикой безопасности".into()),
            }
        }
        Err(err) => UnlockResultResp {
            ok: false,
            profile_id: None,
            rune_id: None,
            error: Some(err.to_string()),
        },
    };

    attach_cors_headers(Json(resp).into_response(), origin)
}

pub fn build_biometric_router(state: IpcState) -> Router {
    Router::new()
        .route(
            "/v1/biometric/status",
            get(status_handler).options(cors_preflight_handler),
        )
        .route(
            "/v1/biometric/enroll",
            post(enroll_handler).options(cors_preflight_handler),
        )
        .route(
            "/v1/biometric/disable",
            post(disable_handler).options(cors_preflight_handler),
        )
        .route(
            "/v1/biometric/unlock",
            post(unlock_handler).options(cors_preflight_handler),
        )
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_core::{keys::SeedWordCount, lock::KdfParams};
    use rune_daemon::{
        ipc::{IpcConfig, bind_loopback_tcp},
        storage::DaemonStorage,
    };
    use std::time::Duration;

    #[tokio::test]
    async fn disable_handler_requires_active_session_or_valid_password() {
        let dir = tempfile::tempdir().unwrap();
        let storage = DaemonStorage::open(&dir.path().join("bio-auth.db"))
            .await
            .unwrap();
        let engine = Arc::new(Mutex::new(DaemonEngine::new(
            storage,
            KdfParams::fast_for_tests(),
            None,
        )));

        // Create two profiles: Alice and Bob, enable biometrics on both, then keep Bob active.
        let (alice_id, bob_id) = {
            let mut eng = engine.lock().await;
            let alice = eng
                .create_account(
                    "Alice",
                    "alice-pw-123",
                    false,
                    SeedWordCount::Words12,
                    "Mac",
                )
                .await
                .unwrap();
            eng.set_biometric_enabled(alice.profile_id, true)
                .await
                .unwrap();
            eng.lock_profile().await;

            let bob = eng
                .create_account("Bob", "bob-pw-456", false, SeedWordCount::Words12, "Mac")
                .await
                .unwrap();
            eng.set_biometric_enabled(bob.profile_id, true)
                .await
                .unwrap();
            (alice.profile_id, bob.profile_id)
        };

        let (listener, addr) = bind_loopback_tcp(0).await.unwrap();
        let origin = "http://127.0.0.1:5173".to_string();
        let token = "test-desktop-token".to_string();
        let mut cfg = IpcConfig::default_for_port(addr.port(), vec![origin.clone()]);
        cfg.allowed_origins = vec![origin.clone()];
        let state = IpcState::new(Arc::clone(&engine), Zeroizing::new(token.clone()), cfg);
        let router = build_biometric_router(state);
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let client = reqwest::Client::new();
        let url = format!("http://{addr}/v1/biometric/disable");

        // 1. Bob (active session) tries to disable Alice's biometrics without Alice's password -> 403!
        let resp = client
            .post(&url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Origin", &origin)
            .json(&serde_json::json!({ "profile_id": alice_id.to_string() }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::FORBIDDEN);
        assert!(
            engine
                .lock()
                .await
                .is_biometric_enabled(alice_id)
                .await
                .unwrap(),
            "Alice's biometric flag must remain true after unauthorized disable attempt"
        );

        // 2. Wrong password for Alice -> 403!
        let resp_bad_pw = client
            .post(&url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Origin", &origin)
            .json(&serde_json::json!({
                "profile_id": alice_id.to_string(),
                "password": "wrong-password"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_bad_pw.status(), reqwest::StatusCode::FORBIDDEN);
        assert!(
            engine
                .lock()
                .await
                .is_biometric_enabled(alice_id)
                .await
                .unwrap()
        );

        // 3. Valid password for locked Alice -> 200 OK & disabled!
        let resp_good_pw = client
            .post(&url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Origin", &origin)
            .json(&serde_json::json!({
                "profile_id": alice_id.to_string(),
                "password": "alice-pw-123"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_good_pw.status(), reqwest::StatusCode::OK);
        assert!(
            !engine
                .lock()
                .await
                .is_biometric_enabled(alice_id)
                .await
                .unwrap()
        );

        // 4. Bob disables his OWN active unlocked session without resending password -> 200 OK!
        let resp_self = client
            .post(&url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Origin", &origin)
            .json(&serde_json::json!({ "profile_id": bob_id.to_string() }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_self.status(), reqwest::StatusCode::OK);
        assert!(
            !engine
                .lock()
                .await
                .is_biometric_enabled(bob_id)
                .await
                .unwrap()
        );

        // 5. Once locked, Bob cannot disable without password -> 403!
        {
            let mut eng = engine.lock().await;
            eng.set_biometric_enabled(bob_id, true).await.unwrap();
            eng.lock_profile().await;
        }
        let resp_locked = client
            .post(&url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Origin", &origin)
            .json(&serde_json::json!({ "profile_id": bob_id.to_string() }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_locked.status(), reqwest::StatusCode::FORBIDDEN);
        assert!(
            engine
                .lock()
                .await
                .is_biometric_enabled(bob_id)
                .await
                .unwrap()
        );

        server.abort();
    }

    #[tokio::test]
    async fn wipe_cleanup_purges_keychain_on_local_delete_and_account_wiped() {
        let dir = tempfile::tempdir().unwrap();
        let storage = DaemonStorage::open(&dir.path().join("bio-wipe.db"))
            .await
            .unwrap();
        let mut raw_engine = DaemonEngine::new(storage, KdfParams::fast_for_tests(), None);

        // Pre-seed two enrolled profiles BEFORE starting the cleanup listener to prove cold-boot
        // startup seeding is synchronous (no sleep needed!) and handles selective duress wipes!
        let p_duress = {
            let a = raw_engine
                .create_account("DuressUser", "pw-duress-real", false, SeedWordCount::Words12, "Mac")
                .await
                .unwrap();
            raw_engine
                .profiles_mut()
                .set_duress_password("pw-duress-real", "panic-911")
                .await
                .unwrap();
            raw_engine
                .set_biometric_enabled(a.profile_id, true)
                .await
                .unwrap();
            raw_engine.lock_profile().await;
            a.profile_id
        };
        let p_innocent = {
            let b = raw_engine
                .create_account("Innocent", "pw-innocent", false, SeedWordCount::Words12, "Mac")
                .await
                .unwrap();
            raw_engine
                .set_biometric_enabled(b.profile_id, true)
                .await
                .unwrap();
            raw_engine.lock_profile().await;
            b.profile_id
        };

        let events_rx = raw_engine.subscribe_events();
        let engine = Arc::new(Mutex::new(raw_engine));

        let deleted_ids: Arc<Mutex<Vec<Uuid>>> = Arc::new(Mutex::new(Vec::new()));
        let deleted_cb = Arc::clone(&deleted_ids);
        // Awaits initial seeding BEFORE returning -> zero cold-boot race!
        let task = spawn_biometric_wipe_cleanup_with(Arc::clone(&engine), events_rx, move |pid| {
            let deleted_cb = Arc::clone(&deleted_cb);
            Box::pin(async move {
                deleted_cb.lock().await.push(pid);
            })
        })
        .await;

        let (p1, p2) = {
            let mut eng = engine.lock().await;
            let a = eng
                .create_account("One", "pw1", false, SeedWordCount::Words12, "Mac")
                .await
                .unwrap();
            eng.lock_profile().await;
            let b = eng
                .create_account("Two", "pw2", false, SeedWordCount::Words12, "Mac")
                .await
                .unwrap();
            (a.profile_id, b.profile_id)
        };

        // 1. Trigger LocalProfileDeleted for p1.
        {
            let mut eng = engine.lock().await;
            assert!(eng.delete_local_profile(p1).await.unwrap());
        }
        // 2. Trigger AccountWiped for active p2 via `delete_from_this_device` (full removal).
        {
            let mut eng = engine.lock().await;
            eng.delete_from_this_device("pw2").await.unwrap();
        }
        // 3. Trigger SELECTIVE duress wipe (`revoke_device: false`, row stays in SQLite with
        //    `biometric_enabled = 0`!) on `p_duress` via `verify_profile_password` while active!
        {
            let mut eng = engine.lock().await;
            let _ = eng
                .unlock_profile(Some(p_duress), "pw-duress-real")
                .await
                .unwrap();
            assert!(eng.profiles().active_session().is_some());
            assert!(
                !eng.verify_profile_password(p_duress, "panic-911")
                    .await
                    .unwrap(),
                "duress password must fail verification"
            );
            assert!(
                eng.profiles().active_session().is_none(),
                "duress wipe via verify_profile_password must immediately lock the active session"
            );
            assert!(
                eng.list_all_profile_ids().await.unwrap().contains(&p_duress),
                "selective duress wipe keeps profile row while scrubbing biometric_enabled = 0"
            );
            assert!(!eng.is_biometric_enabled(p_duress).await.unwrap());
        }

        // Wait up to 1s for all three cleanup callbacks to fire.
        for _ in 0..40 {
            let cur = deleted_ids.lock().await;
            if cur.contains(&p1) && cur.contains(&p2) && cur.contains(&p_duress) {
                break;
            }
            drop(cur);
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let final_deleted = deleted_ids.lock().await.clone();
        assert!(
            final_deleted.contains(&p1),
            "LocalProfileDeleted must trigger Keychain deletion for p1"
        );
        assert!(
            final_deleted.contains(&p2),
            "AccountWiped (full delete) must trigger Keychain deletion for p2"
        );
        assert!(
            final_deleted.contains(&p_duress),
            "AccountWiped (selective duress wipe with revoke_device=false) must STILL trigger Keychain deletion for p_duress"
        );
        assert!(
            !final_deleted.contains(&p_innocent),
            "Unrelated enrolled profile p_innocent must NOT have its Keychain entry deleted"
        );

        task.abort();
    }
}
