use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Context, Result};
use jni::objects::{JObject, JString};
use jni::sys::{jboolean, jstring, JNI_FALSE, JNI_TRUE};
use toloo_lib::base64url;
use toloo_lib::crypto::{ed25519_generate, x25519_generate};
use toloo_lib::pool::Pool;
use toloo_lib::transport::server::{run_relay, EndpointConfig, RelayConfig};
use toloo_lib::types::{Keypair, LocalNode};

use crate::pool_lock::PoolLock;
use crate::relay_host::RelayHostConfig;

struct RunningRelay {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    join: Option<std::thread::JoinHandle<()>>,
    _pool: Arc<Pool>,
    _lock: PoolLock,
}

static RUNNING: Mutex<Option<RunningRelay>> = Mutex::new(None);

fn start_relay(config_json: &str) -> Result<()> {
    let config: RelayHostConfig =
        serde_json::from_str(config_json).context("parsing relay service config")?;
    let mut running = RUNNING
        .lock()
        .map_err(|_| anyhow!("relay service state poisoned"))?;
    if running.is_some() {
        return Ok(());
    }
    let data_dir = Path::new(&config.data_dir);
    let lock = PoolLock::try_acquire(data_dir)?
        .ok_or_else(|| anyhow!("pool is still held by the UI process"))?;
    let pool_path = data_dir.join("pool");
    let pool = Arc::new(Pool::open(
        pool_path
            .to_str()
            .ok_or_else(|| anyhow!("relay storage path is not valid UTF-8"))?,
        crate::engine::native_pool_config(),
    )?);
    let addr: SocketAddr = format!("0.0.0.0:{}", config.port)
        .parse()
        .context("invalid relay service port")?;
    let relay_config = Arc::new(RelayConfig {
        node: config.node,
        endpoints: vec![EndpointConfig {
            addr,
            proto: config.proto,
            path: Some("/".to_owned()),
            tls: None,
        }],
        pool: Arc::clone(&pool),
        rooms: config.rooms,
        metrics: None,
        batch_processor: None,
    });
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let join = std::thread::Builder::new()
        .name("toloo-relay-service".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let Ok(runtime) = runtime else {
                return;
            };
            let result: Result<()> = runtime.block_on(async move {
                tokio::select! {
                    result = run_relay(relay_config) => result,
                    _ = stop_rx => Ok(()),
                }
            });
            if let Err(error) = result {
                eprintln!("relay service stopped: {error:#}");
            }
        })?;
    *running = Some(RunningRelay {
        stop: Some(stop_tx),
        join: Some(join),
        _pool: pool,
        _lock: lock,
    });
    Ok(())
}

fn stop_relay() {
    let Ok(mut guard) = RUNNING.lock() else {
        return;
    };
    let Some(mut running) = guard.take() else {
        return;
    };
    if let Some(stop) = running.stop.take() {
        let _ = stop.send(());
    }
    if let Some(join) = running.join.take() {
        let _ = join.join();
    }
}

fn test_node() -> LocalNode {
    let (sig_pub, sig_priv) = ed25519_generate();
    let (enc_pub, enc_priv) = x25519_generate();
    LocalNode {
        sig: Keypair {
            pub_key: base64url::encode(&sig_pub),
            priv_key: base64url::encode(&sig_priv),
        },
        enc: Keypair {
            pub_key: base64url::encode(&enc_pub),
            priv_key: base64url::encode(&enc_priv),
        },
    }
}

#[no_mangle]
pub extern "system" fn Java_com_irandawn_toloo_RelayHostService_nativeStartRelay(
    mut env: jni::JNIEnv,
    _this: JObject,
    config: JString,
) -> jboolean {
    let config: String = match env.get_string(&config) {
        Ok(value) => value.into(),
        Err(error) => {
            eprintln!("relay service config error: {error}");
            return JNI_FALSE;
        }
    };
    match start_relay(&config) {
        Ok(()) => JNI_TRUE,
        Err(error) => {
            eprintln!("relay service start failed: {error:#}");
            JNI_FALSE
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_irandawn_toloo_RelayHostService_nativeStopRelay(
    _env: jni::JNIEnv,
    _this: JObject,
) {
    stop_relay();
}

#[no_mangle]
pub extern "system" fn Java_com_irandawn_toloo_RelayServiceSmokeActivity_nativeTestConfig(
    mut env: jni::JNIEnv,
    _this: JObject,
    data_dir: JString,
) -> jstring {
    let data_dir: String = match env.get_string(&data_dir) {
        Ok(value) => value.into(),
        Err(error) => {
            eprintln!("relay smoke config error: {error}");
            return std::ptr::null_mut();
        }
    };
    let config = RelayHostConfig {
        data_dir,
        node: test_node(),
        rooms: HashMap::new(),
        port: 17701,
        proto: "ws".to_owned(),
    };
    match serde_json::to_string(&config) {
        Ok(json) => match env.new_string(json) {
            Ok(value) => value.into_raw(),
            Err(error) => {
                eprintln!("relay smoke config string error: {error}");
                std::ptr::null_mut()
            }
        },
        Err(error) => {
            eprintln!("relay smoke config encode error: {error}");
            std::ptr::null_mut()
        }
    }
}
