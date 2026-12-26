//! Native OS biometric unlock (macOS Touch ID via `LocalAuthentication` + Keychain).
//!
//! Security model:
//! - The local device password is verified against the profile's Argon2id `WrappedKeySlot`,
//!   confirmed via hardware biometric prompt (`LAPolicyDeviceOwnerAuthenticationWithBiometrics`),
//!   and stored strictly in the OS Login Keychain (`dev.rune.app.biometric`).
//! - On unlock, the Keychain secret is fetched into a `Zeroizing<String>` inside Rust and
//!   passed directly to `DaemonEngine::unlock_profile` — it is NEVER returned to the WebView JS.

use axum::{
    Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rune_daemon::{
    ipc::{IpcState, attach_cors_headers, cors_preflight_handler},
    profile::ProfileUnlockResult,
};
use serde::{Deserialize, Serialize};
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

    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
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

    pub fn keychain_get(account: &str) -> Result<Zeroizing<String>, String> {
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

    pub fn keychain_delete(account: &str) {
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

    pub fn keychain_get(_account: &str) -> Result<Zeroizing<String>, String> {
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
        let eng = state.engine().lock().await;
        eng.verify_profile_password(pid, &password)
            .await
            .unwrap_or(false)
    };
    if !valid_pw {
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

    let account_key = pid.to_string();
    if let Err(err) = platform::keychain_set(&account_key, &password) {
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
        platform::keychain_delete(&account_key);
        return attach_cors_headers(
            Json(BasicResultResp {
                ok: false,
                error: Some(err.to_string()),
            })
            .into_response(),
            origin,
        );
    }

    attach_cors_headers(
        Json(BasicResultResp {
            ok: true,
            error: None,
        })
        .into_response(),
        origin,
    )
}

async fn disable_handler(
    State(state): State<IpcState>,
    headers: HeaderMap,
    Json(req): Json<ProfileIdReq>,
) -> Response {
    let origin = match state.verify_http_security(&headers) {
        Ok(o) => o,
        Err(code) => return code.into_response(),
    };
    if let Ok(pid) = Uuid::parse_str(&req.profile_id) {
        platform::keychain_delete(&pid.to_string());
        let _ = state
            .engine()
            .lock()
            .await
            .set_biometric_enabled(pid, false)
            .await;
    }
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

    let auth_res = tokio::task::spawn_blocking(|| {
        platform::evaluate_biometric("Разблокировать профиль Rune")
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    if let Err(err) = auth_res {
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

    let account_key = pid.to_string();
    let password = match platform::keychain_get(&account_key) {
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

    let unlock_res = {
        let mut eng = state.engine().lock().await;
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
            platform::keychain_delete(&account_key);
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
        | Ok(ProfileUnlockResult::MaxAttemptsWiped { .. }) => UnlockResultResp {
            ok: false,
            profile_id: None,
            rune_id: None,
            error: Some("Профиль был сброшен политикой безопасности".into()),
        },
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
