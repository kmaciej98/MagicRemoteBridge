// SPDX-License-Identifier: Apache-2.0

use std::{
    future::Future,
    net::IpAddr,
    sync::{mpsc, Arc},
    time::Duration,
};

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{runtime::Runtime, time::timeout};

use crate::{
    luna::{self, quote},
    ssh::Session,
    TvError, APP_ID,
};

const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);
/// A TV that is busy takes its time.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(120);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

const UPLOAD_FOLDER: &str = "/media/developer/temp";

/// How to log in to a TV.
#[derive(Clone)]
pub struct TvAccess {
    pub address: IpAddr,
    /// 9922
    pub port: u16,
    /// "prisoner"
    pub user: String,
    /// From [`fetch_private_key`](crate::fetch_private_key).
    pub private_key: String,
    pub passphrase: String,
    /// What [`TvConnection::host_key`] returned when the TV was paired. `None` accepts any TV.
    pub host_key: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TvInfo {
    /// For example "OLED55C15LA".
    pub model: String,
    /// The version of webOS.
    pub sdk_version: String,
}

impl TvInfo {
    /// A name for the user.
    pub fn name(&self) -> String {
        match self.model.as_str() {
            "" => "LG TV".to_owned(),
            model => format!("LG {model}"),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct TvAppInfo {
    pub id: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallStep {
    /// In bytes.
    Uploading {
        sent: usize,
        total: usize,
    },
    Installing,
}

/// An SSH connection to a TV.
pub struct TvConnection {
    session: Arc<Session>,
    /// Only empty while the connection is dropped.
    runtime: Option<Runtime>,
}

impl TvConnection {
    pub fn open(access: &TvAccess) -> Result<Self, TvError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("tv-connection")
            .enable_all()
            .build()
            .map_err(|e| TvError::Connection(e.to_string()))?;
        let access = access.clone();
        let session = wait(&runtime, async move { Session::open(&access).await });
        match session {
            Ok(session) => Ok(Self {
                session: Arc::new(session),
                runtime: Some(runtime),
            }),
            Err(e) => {
                runtime.shutdown_background();
                Err(e)
            }
        }
    }

    /// The fingerprint of the key with which the TV has identified itself.
    pub fn host_key(&self) -> &str {
        &self.session.host_key
    }

    pub fn info(&self) -> Result<TvInfo, TvError> {
        let parameters = json!({ "keys": ["modelName", "sdkVersion"] });
        let reply = self.call(
            "luna://com.webos.service.tv.systemproperty/getSystemInfo",
            parameters,
        )?;
        let text = |field: &str| reply[field].as_str().unwrap_or_default().to_owned();
        Ok(TvInfo {
            model: text("modelName"),
            sdk_version: text("sdkVersion"),
        })
    }

    /// The apps that were installed in Developer Mode.
    pub fn apps(&self) -> Result<Vec<TvAppInfo>, TvError> {
        let mut reply = self.call(
            "luna://com.webos.applicationManager/dev/listApps",
            json!({}),
        )?;
        serde_json::from_value(reply["apps"].take())
            .map_err(|_| TvError::Connection("the TV gives no list of its apps".into()))
    }

    /// Installs a package from [`build_package`](crate::build_package), also over an older version.
    pub fn install(
        &self,
        ipk: &[u8],
        progress: &mut dyn FnMut(InstallStep),
    ) -> Result<(), TvError> {
        let (steps, reported) = mpsc::channel();
        let (session, ipk) = (self.session.clone(), ipk.to_vec());
        let result = self.start(async move { install(&session, &ipk, &steps).await });
        // Ends when the task is finished and has dropped its side of the channel.
        reported.iter().for_each(progress);
        result.recv().unwrap_or_else(|_| Err(aborted()))
    }

    pub fn remove(&self, id: &str) -> Result<(), TvError> {
        let (session, parameters) = (self.session.clone(), json!({ "id": id, "subscribe": true }));
        self.wait(async move {
            let uri = "luna://com.webos.appInstallService/dev/remove";
            luna::subscribe(&session, uri, &parameters, INSTALL_TIMEOUT, |reply| {
                is_done(reply, "removed")
            })
            .await
        })
    }

    pub fn launch(&self, id: &str) -> Result<(), TvError> {
        self.call(
            "luna://com.webos.applicationManager/launch",
            json!({ "id": id }),
        )
        .map(drop)
    }

    pub fn close_app(&self, id: &str) -> Result<(), TvError> {
        self.call(
            "luna://com.webos.applicationManager/dev/closeByAppId",
            json!({ "id": id }),
        )
        .map(drop)
    }

    /// Adds the app to the list of inputs of the TV, next to the HDMI inputs.
    pub fn add_input(&self, label: &str, description: &str) -> Result<(), TvError> {
        let parameters = json!({
            "appId": APP_ID,
            "pigImage": "",
            "mvpdIcon": "",
            "type": "MVPD_IP",
            "showPopup": true,
            "label": label,
            "description": description,
        });
        self.call("luna://com.webos.service.eim/addDevice", parameters)
            .map(drop)
    }

    pub fn remove_input(&self) -> Result<(), TvError> {
        self.call(
            "luna://com.webos.service.eim/deleteDevice",
            json!({ "appId": APP_ID }),
        )
        .map(drop)
    }

    fn call(&self, uri: &'static str, parameters: Value) -> Result<Value, TvError> {
        let session = self.session.clone();
        self.wait(async move { luna::call(&session, uri, &parameters, CALL_TIMEOUT).await })
    }

    fn wait<T: Send + 'static>(
        &self,
        task: impl Future<Output = Result<T, TvError>> + Send + 'static,
    ) -> Result<T, TvError> {
        self.start(task).recv().unwrap_or_else(|_| Err(aborted()))
    }

    fn start<T: Send + 'static>(
        &self,
        task: impl Future<Output = Result<T, TvError>> + Send + 'static,
    ) -> mpsc::Receiver<Result<T, TvError>> {
        start(
            self.runtime
                .as_ref()
                .expect("it is there until the connection is dropped"),
            task,
        )
    }
}

impl Drop for TvConnection {
    fn drop(&mut self) {
        let session = self.session.clone();
        let _ = self.wait(async move {
            let _ = timeout(CLOSE_TIMEOUT, session.close()).await;
            Ok(())
        });
        if let Some(runtime) = self.runtime.take() {
            // Dropping it would panic in a thread of another runtime.
            runtime.shutdown_background();
        }
    }
}

/// Waits in a way that works in every thread. `Runtime::block_on` panics in a thread that belongs to a runtime.
fn wait<T: Send + 'static>(
    runtime: &Runtime,
    task: impl Future<Output = Result<T, TvError>> + Send + 'static,
) -> Result<T, TvError> {
    start(runtime, task)
        .recv()
        .unwrap_or_else(|_| Err(aborted()))
}

fn start<T: Send + 'static>(
    runtime: &Runtime,
    task: impl Future<Output = Result<T, TvError>> + Send + 'static,
) -> mpsc::Receiver<Result<T, TvError>> {
    let (sender, receiver) = mpsc::channel();
    runtime.spawn(async move {
        // Nobody waits any more if this fails.
        let _ = sender.send(task.await);
    });
    receiver
}

fn aborted() -> TvError {
    TvError::Connection("the task was aborted".into())
}

/// For the commands that are not Luna calls. `what` is for the error message.
async fn within<T>(
    limit: Duration,
    what: &str,
    task: impl Future<Output = Result<T, TvError>>,
) -> Result<T, TvError> {
    let late = || TvError::Connection(format!("{what} took more than {} seconds", limit.as_secs()));
    timeout(limit, task).await.unwrap_or_else(|_| Err(late()))
}

async fn install(
    session: &Session,
    ipk: &[u8],
    steps: &mpsc::Sender<InstallStep>,
) -> Result<(), TvError> {
    let path = format!("{UPLOAD_FOLDER}/{APP_ID}.ipk");
    let report = |step| {
        // The caller waits for the steps, so this cannot fail before the task is finished.
        let _ = steps.send(step);
    };
    let result = async {
        within(
            UPLOAD_TIMEOUT,
            "the upload",
            upload(session, ipk, &path, &|sent| {
                report(InstallStep::Uploading {
                    sent,
                    total: ipk.len(),
                });
            }),
        )
        .await?;
        report(InstallStep::Installing);
        let uri = "luna://com.webos.appInstallService/dev/install";
        // The id is the one that LG's tools use for every app. The TV takes the real one from the package.
        let parameters = json!({ "id": "com.ares.defaultName", "ipkUrl": path, "subscribe": true });
        luna::subscribe(session, uri, &parameters, INSTALL_TIMEOUT, |reply| {
            is_done(reply, "installed")
        })
        .await
    }
    .await;
    // The package contains the pairing key, so it does not stay there, whatever happened.
    let cleanup = format!("/bin/rm -f {}", quote(&path));
    let _ = within(
        CALL_TIMEOUT,
        "deleting the package",
        session.run(&cleanup, &[], &|_| {}),
    )
    .await;
    result
}

async fn upload(
    session: &Session,
    content: &[u8],
    path: &str,
    sent: &(dyn Fn(usize) + Sync),
) -> Result<(), TvError> {
    // The package contains the pairing key: nobody else on the TV may read it, also not a file that a failed attempt left behind.
    let command = format!(
        "umask 077 && /bin/mkdir -p {folder} && /bin/rm -f {path} && /bin/cat > {path}",
        folder = quote(UPLOAD_FOLDER),
        path = quote(path)
    );
    let output = session.run(&command, content, sent).await?;
    if output.status != Some(0) {
        return Err(TvError::Rejected(format!(
            "the package could not be stored: {}",
            output.stderr.trim()
        )));
    }
    // A full disk does not always make "cat" fail.
    let stored = session
        .run(&format!("/bin/cat {}", quote(path)), &[], &|_| {})
        .await?;
    if stored.stdout != content {
        return Err(TvError::Rejected(
            "the package was not stored completely".into(),
        ));
    }
    Ok(())
}

/// Reads the progress of an installation or a removal. `goal` is the state in which it is finished.
fn is_done(reply: &Value, goal: &str) -> Option<Result<(), TvError>> {
    let details = &reply["details"];
    let state = details["state"].as_str()?;
    let failed = state.to_ascii_lowercase().contains("failed");
    if failed {
        let reason = details["reason"].as_str().unwrap_or(state);
        return Some(Err(TvError::Rejected(reason.to_owned())));
    }
    (state.contains(goal) || state.contains("SUCCESS")).then_some(Ok(()))
}
