//! One process-wide bridge, owned by Application. No Activity, View or audio
//! frames are retained here. CPAL uses the same context for device discovery.
use super::{Configuration, Desktop};
use jni::{
    EnvUnowned, JavaVM,
    errors::{Result as JResult, ThrowRuntimeExAndDefault},
    jni_sig, jni_str,
    objects::{JByteArray, JObject, JString},
    refs::Global,
};
use rble_core::{Error, Result, ServerAddress};
use std::{path::PathBuf, sync::OnceLock};
use zeroize::Zeroizing;

struct Bridge {
    java: JavaVM,
    callbacks: Global<JObject<'static>>,
    app: Global<JObject<'static>>,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();
static SESSION: OnceLock<Desktop> = OnceLock::new();

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaozj_rble_Native_start<'local>(
    mut caller: EnvUnowned<'local>,
    this: JObject<'local>,
    app: JObject<'local>,
    path: JString<'local>,
    media: JString<'local>,
    build: i32,
) -> bool {
    caller
        .with_env(|env| -> JResult<bool> {
            if SESSION.get().is_some() {
                return Ok(true);
            }
            let directory = PathBuf::from(path.to_string());
            let bridge = Bridge {
                java: env.get_java_vm()?,
                callbacks: env.new_global_ref(&this)?,
                app: env.new_global_ref(&app)?,
            };
            if BRIDGE.set(bridge).is_err() {
                return Ok(false);
            }
            let Some(bridge) = BRIDGE.get() else {
                return Ok(false);
            };
            // SAFETY: the Application and JavaVM globals outlive all streams and
            // remain valid for this process. OnceLock permits initialization once.
            unsafe {
                ndk_context::initialize_android_context(
                    bridge.java.get_raw().cast(),
                    bridge.app.as_obj().as_raw().cast(),
                );
            }
            let config = Configuration::local(directory);
            #[cfg(debug_assertions)]
            let config = if let Ok(ca) = std::fs::read(config.directory.join("loopback.pem")) {
                Configuration {
                    directory: config.directory.join("lab"),
                    loopback_ca: Some(ca),
                }
            } else {
                config
            };
            let session = Desktop::start_with_cache(
                config,
                Some(PathBuf::from(media.to_string())),
                build.max(0) as u32,
                move |event| {
                    let Ok(bytes) = serde_json::to_vec(&event) else {
                        return;
                    };
                    let bytes = Zeroizing::new(bytes);
                    let _: JResult<()> = bridge.java.attach_current_thread(|env| {
                        let payload = env.byte_array_from_slice(&bytes)?;
                        env.call_method(
                            bridge.callbacks.as_obj(),
                            jni_str!("onUpdate"),
                            jni_sig!("([B)V"),
                            &[(&payload).into()],
                        )?;
                        Ok(())
                    });
                },
            );
            Ok(session.is_ok_and(|s| SESSION.set(s).is_ok()))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaozj_rble_Native_send<'local>(
    mut caller: EnvUnowned<'local>,
    _this: JObject<'local>,
    bytes: JByteArray<'local>,
) -> bool {
    caller
        .with_env(|env| -> JResult<bool> {
            if !(1..=super::MAX_COMMAND).contains(&bytes.len(env)?) {
                return Ok(false);
            }
            let input = Zeroizing::new(env.convert_byte_array(&bytes)?);
            let Some(command) = super::decode_command(&input) else {
                return Ok(false);
            };
            Ok(SESSION.get().is_some_and(|s| s.dispatch(command)))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// Called only by the app update worker, independent of login and the voice
/// executor. Android's own package manager handles signing certificates.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaozj_rble_Native_fetchUpdate<'local>(
    mut caller: EnvUnowned<'local>,
    _this: JObject<'local>,
    directory: JString<'local>,
    installed: JString<'local>,
    version: JString<'local>,
    build: i32,
) -> jni::sys::jstring {
    use rble_core::updates::{self, Issue};
    use serde_json::json;
    caller
        .with_env(|env| -> JResult<jni::sys::jstring> {
            let download = || -> std::result::Result<_, Issue> {
                let folder = PathBuf::from(directory.to_string());
                let source = PathBuf::from(installed.to_string());
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let Some(offer) = rt.block_on(updates::check(
                    "android-arm64",
                    &version.to_string(),
                    build.try_into().map_err(|_| Issue::Invalid)?,
                    &folder,
                ))?
                else {
                    return Ok(json!({"state":"current"}));
                };
                rt.block_on(offer.download(&folder, Some(&source), |_| {}))?;
                Ok(
                    json!({"state":"ready","file":offer.file(),"name":offer.name(),
                "build":offer.build(),"required":offer.required(),"sha256":offer.sha256(),"expires":offer.expires_at()}),
                )
            };
            let result = download().unwrap_or_else(|e| {
                json!({"state":match e {
                    Issue::Network=>"offline",Issue::Storage=>"storage",Issue::Stale=>"stale",
                    Issue::Invalid=>"invalid",
                }})
            });
            Ok(JString::from_str(env, result.to_string())?.into_raw())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

pub fn read(server: &ServerAddress) -> Result<String> {
    let bridge = BRIDGE.get().ok_or(Error::Cache)?;
    let value = bridge
        .java
        .attach_current_thread(|env| -> JResult<Option<Vec<u8>>> {
            let host = JString::from_str(env, server.host())?;
            let value = env
                .call_method(
                    bridge.callbacks.as_obj(),
                    jni_str!("readCredential"),
                    jni_sig!("(Ljava/lang/String;)[B"),
                    &[(&host).into()],
                )?
                .l()?;
            if value.is_null() {
                return Ok(None);
            }
            let bytes = env.cast_local::<JByteArray>(value)?;
            let token = env.convert_byte_array(&bytes)?;
            bytes.set_region(env, 0, &vec![0; token.len()])?;
            Ok(Some(token))
        })
        .map_err(|_| Error::Cache)?
        .ok_or(Error::Cache)?;
    if value.is_empty() {
        return Err(Error::Revoked);
    }
    String::from_utf8(value).map_err(|_| Error::Cache)
}

pub fn store(server: &ServerAddress, token: Option<&str>) -> Result<()> {
    let bridge = BRIDGE.get().ok_or(Error::Cache)?;
    let ok = bridge
        .java
        .attach_current_thread(|env| -> JResult<bool> {
            let host = JString::from_str(env, server.host())?;
            let value = env.byte_array_from_slice(token.unwrap_or_default().as_bytes())?;
            env.call_method(
                bridge.callbacks.as_obj(),
                jni_str!("storeCredential"),
                jni_sig!("(Ljava/lang/String;[B)Z"),
                &[(&host).into(), (&value).into()],
            )?
            .z()
        })
        .map_err(|_| Error::Cache)?;
    ok.then_some(()).ok_or(Error::Cache)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_chaozj_rble_Native_slices<'local>(
    mut caller: EnvUnowned<'local>,
    _this: JObject<'local>,
    data: jni::objects::JIntArray<'local>,
    unit: f32,
    width: f32,
    height: f32,
    output: jni::objects::JFloatArray<'local>,
) -> i32 {
    use crate::slices::{INPUT, OUTPUT, plan};
    caller
        .with_env(|env| -> JResult<i32> {
            if data.len(env)? != INPUT || output.len(env)? < OUTPUT {
                return Ok(0);
            }
            let mut buffer = [0; INPUT];
            let mut result = [0.; OUTPUT];
            env.get_int_array_region(&data, 0, &mut buffer)?;
            let n = plan(&buffer, unit, width, height, &mut result);
            env.set_float_array_region(&output, 0, &result[..n])?;
            Ok(n as i32)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}
