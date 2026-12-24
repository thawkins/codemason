//! An in-memory cluster for tests.
//!
//! [`FakeCluster`] keeps objects in maps and follows the rules of a real
//! cluster that the backend relies on: a new UID for every object, a refusal
//! to create a name twice, deletes by UID, and removal of a secret with the pod
//! that owns it. A created pod runs at once, and a deleted one is gone at once,
//! unless told otherwise.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use k8s_openapi::api::core::v1::{
    ContainerState, ContainerStateRunning, ContainerStatus, PersistentVolumeClaim, Pod, PodStatus,
    Secret,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, Time};
use k8s_openapi::jiff::Timestamp;
use kube::ResourceExt as _;
use parking_lot::Mutex;

use super::api::{ClusterApi, ClusterError, PodEvent, ended_at_value};
use super::manifest::{CONTAINER, ENDED_AT_ANNOTATION};
use super::start::{Progress, progress};
use crate::backend::{SandboxCommand, SandboxOutput};

/// A command [`FakeCluster`] was asked to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeExec {
    /// The pod's name.
    pub pod: String,
    /// The script.
    pub script: String,
    /// The input, if any.
    pub stdin: Option<String>,
    /// The time limit.
    pub timeout: Duration,
}

/// An in-memory [`ClusterApi`].
#[derive(Default)]
pub struct FakeCluster {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pods: BTreeMap<String, Pod>,
    volumes: BTreeMap<String, PersistentVolumeClaim>,
    secrets: BTreeMap<String, Secret>,
    new_pod_status: Option<PodStatus>,
    delays: BTreeMap<String, Duration>,
    panics: Option<String>,
    lost_answer: Option<ClusterError>,
    kept_reads: usize,
    /// Reads left before a deleted object is gone, by method and name.
    leaving: BTreeMap<(&'static str, String), usize>,
    missing: Vec<String>,
    /// Events with the UID of their pod.
    events: Vec<(String, PodEvent)>,
    created: usize,
    calls: Vec<String>,
    failures: BTreeMap<String, ClusterError>,
    /// The one coming call that fails, counted from 1, by method.
    single_failures: BTreeMap<String, (usize, ClusterError)>,
    execs: Vec<FakeExec>,
    results: VecDeque<Result<SandboxOutput, ClusterError>>,
}

impl State {
    /// Records a call and returns the failure set for it.
    fn enter(&mut self, call: &str, argument: &str) -> Result<(), ClusterError> {
        self.calls
            .push(format!("{call} {argument}").trim_end().to_string());
        assert!(self.panics.as_deref() != Some(call), "asked to panic");
        if let Some((left, error)) = self.single_failures.get_mut(call) {
            *left -= 1;
            if *left == 0 {
                let error = error.clone();
                self.single_failures.remove(call);
                return Err(error);
            }
        }
        self.failures.get(call).cloned().map_or(Ok(()), Err)
    }

    /// Whether a deleted object is gone at this read of it.
    fn has_left(&mut self, call: &'static str, name: &str) -> bool {
        let key = (call, name.to_string());
        match self.leaving.get_mut(&key) {
            None => false,
            Some(0) => self.leaving.remove(&key).is_some(),
            Some(reads) => {
                *reads -= 1;
                false
            }
        }
    }

    /// The metadata of a newly stored object.
    fn stored(&mut self, metadata: &ObjectMeta) -> ObjectMeta {
        self.created += 1;
        ObjectMeta {
            uid: Some(format!("uid-{}", self.created)),
            resource_version: Some("1".to_string()),
            // A real cluster would not take one from the caller.
            creation_timestamp: metadata
                .creation_timestamp
                .clone()
                .or_else(|| Some(Time(Timestamp::now()))),
            ..metadata.clone()
        }
    }
}

impl FakeCluster {
    /// Every call so far: the method's name and its object or selector, such
    /// as `create_pod cdmn-1234`.
    #[must_use]
    pub fn calls(&self) -> Vec<String> {
        self.state.lock().calls.clone()
    }

    /// The commands so far, including failed ones.
    #[must_use]
    pub fn execs(&self) -> Vec<FakeExec> {
        self.state.lock().execs.clone()
    }

    /// Makes every call of the method `call` fail with `error`.
    pub fn fail(&self, call: &str, error: ClusterError) {
        self.state.lock().failures.insert(call.to_string(), error);
    }

    /// Ends [`FakeCluster::fail`] for `call`.
    pub fn recover(&self, call: &str) {
        self.state.lock().failures.remove(call);
    }

    /// Makes only the `nth` coming call of the method `call` fail with `error`.
    /// The next one is number 1.
    pub fn fail_nth(&self, call: &str, nth: usize, error: ClusterError) {
        let mut state = self.state.lock();
        state
            .single_failures
            .insert(call.to_string(), (nth.max(1), error));
    }

    /// Makes the next call of `pod`, `pod_events`, `create_pod` or
    /// `create_secret` take `delay` before it does anything.
    pub fn delay_next(&self, call: &str, delay: Duration) {
        self.state.lock().delays.insert(call.to_string(), delay);
    }

    /// Makes every call of the method `call` panic.
    pub fn panic_in(&self, call: &str) {
        self.state.lock().panics = Some(call.to_string());
    }

    /// Makes `create_pod` create its pod and yet fail with `error`.
    pub fn lose_created_pod(&self, error: ClusterError) {
        self.state.lock().lost_answer = Some(error);
    }

    /// Waits as long as [`FakeCluster::delay_next`] asked for `call`.
    async fn delay(&self, call: &str) {
        let delay = self.state.lock().delays.remove(call);
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
    }

    /// Queues the result of a coming command on an existing pod. Without one,
    /// a command succeeds and prints nothing.
    pub fn next_exec(&self, result: Result<SandboxOutput, ClusterError>) {
        self.state.lock().results.push_back(result);
    }

    /// Sets the permissions the user lacks.
    pub fn set_missing_permissions(&self, missing: Vec<String>) {
        self.state.lock().missing = missing;
    }

    /// Reports `event` about the pod with `uid`.
    pub fn add_event(&self, uid: &str, event: PodEvent) {
        self.state.lock().events.push((uid.to_string(), event));
    }

    /// Sets the status of every pod created from now on.
    pub fn set_new_pod_status(&self, status: PodStatus) {
        self.state.lock().new_pod_status = Some(status);
    }

    /// Lets a pod deleted from now on, and then its secret, be read `reads`
    /// more times before it is gone.
    pub fn keep_deleted(&self, reads: usize) {
        self.state.lock().kept_reads = reads;
    }

    /// Replaces the status of the pod called `name`, if there is one.
    pub fn set_pod_status(&self, name: &str, status: PodStatus) {
        if let Some(pod) = self.state.lock().pods.get_mut(name) {
            pod.status = Some(status);
        }
    }
}

#[async_trait]
impl ClusterApi for FakeCluster {
    async fn missing_permissions(&self) -> Result<Vec<String>, ClusterError> {
        let mut state = self.state.lock();
        state.enter("missing_permissions", "")?;
        Ok(state.missing.clone())
    }

    async fn pod(&self, name: &str) -> Result<Option<Pod>, ClusterError> {
        self.delay("pod").await;
        let mut state = self.state.lock();
        state.enter("pod", name)?;
        if state.has_left("pod", name) {
            state.pods.remove(name);
        }
        Ok(state.pods.get(name).cloned())
    }

    async fn pods(&self, selector: &str) -> Result<Vec<Pod>, ClusterError> {
        let mut state = self.state.lock();
        state.enter("pods", selector)?;
        Ok(selected(&state.pods, selector))
    }

    async fn create_pod(&self, pod: &Pod) -> Result<Pod, ClusterError> {
        self.delay("create_pod").await;
        let mut state = self.state.lock();
        let name = pod.name_any();
        state.enter("create_pod", &name)?;
        refuse_existing(&state.pods, &name)?;
        let running = PodStatus {
            phase: Some("Running".to_string()),
            container_statuses: Some(vec![ContainerStatus {
                name: CONTAINER.to_string(),
                state: Some(ContainerState {
                    running: Some(ContainerStateRunning::default()),
                    ..ContainerState::default()
                }),
                ..ContainerStatus::default()
            }]),
            ..PodStatus::default()
        };
        let pod = Pod {
            metadata: state.stored(&pod.metadata),
            spec: pod.spec.clone(),
            status: Some(state.new_pod_status.clone().unwrap_or(running)),
        };
        state.pods.insert(name, pod.clone());
        state.lost_answer.clone().map_or(Ok(pod), Err)
    }

    async fn delete_pod(&self, name: &str, uid: &str) -> Result<(), ClusterError> {
        let mut state = self.state.lock();
        state.enter("delete_pod", name)?;
        let reads = state.kept_reads;
        if reads > 0 {
            if let Some(pod) = state.pods.get_mut(name)
                && pod.metadata.uid.as_deref() == Some(uid)
            {
                pod.metadata.deletion_timestamp = Some(Time(Timestamp::now()));
                state.leaving.insert(("pod", name.to_string()), reads);
                state.leaving.insert(("secret", name.to_string()), reads);
            }
            return Ok(());
        }
        remove(&mut state.pods, name, uid);
        let owned = |secret: &Secret| secret.owner_references().iter().any(|o| o.uid == uid);
        state.secrets.retain(|_, secret| !owned(secret));
        Ok(())
    }

    async fn pod_events(&self, pod: &str, uid: &str) -> Result<Vec<PodEvent>, ClusterError> {
        self.delay("pod_events").await;
        let mut state = self.state.lock();
        state.enter("pod_events", pod)?;
        let events = state.events.iter().filter(|(of, _)| of == uid);
        Ok(events.map(|(_, event)| event.clone()).collect())
    }

    async fn volume(&self, name: &str) -> Result<Option<PersistentVolumeClaim>, ClusterError> {
        let mut state = self.state.lock();
        state.enter("volume", name)?;
        Ok(state.volumes.get(name).cloned())
    }

    async fn volumes(&self, selector: &str) -> Result<Vec<PersistentVolumeClaim>, ClusterError> {
        let mut state = self.state.lock();
        state.enter("volumes", selector)?;
        Ok(selected(&state.volumes, selector))
    }

    async fn create_volume(&self, volume: &PersistentVolumeClaim) -> Result<(), ClusterError> {
        let mut state = self.state.lock();
        let name = volume.name_any();
        state.enter("create_volume", &name)?;
        refuse_existing(&state.volumes, &name)?;
        let metadata = state.stored(&volume.metadata);
        let volume = PersistentVolumeClaim {
            metadata,
            ..volume.clone()
        };
        state.volumes.insert(name, volume);
        Ok(())
    }

    async fn set_ended_at(
        &self,
        name: &str,
        uid: &str,
        version: Option<&str>,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), ClusterError> {
        let mut state = self.state.lock();
        state.enter("set_ended_at", name)?;
        let Some(claim) = state.volumes.get_mut(name) else {
            return Err(ClusterError::Rejected(format!("`{name}` not found")));
        };
        if claim.metadata.uid.as_deref() != Some(uid) {
            return Err(ClusterError::Rejected(format!("`{name}` has another UID")));
        }
        refuse_changed(claim, version)?;
        let changed = claim.resource_version().and_then(|old| old.parse().ok());
        claim.metadata.resource_version = Some((changed.unwrap_or(0) + 1).to_string());
        let annotations = claim.annotations_mut();
        match at {
            Some(at) => annotations.insert(ENDED_AT_ANNOTATION.to_string(), ended_at_value(at)),
            None => annotations.remove(ENDED_AT_ANNOTATION),
        };
        Ok(())
    }

    async fn delete_volume(
        &self,
        name: &str,
        uid: &str,
        version: Option<&str>,
    ) -> Result<(), ClusterError> {
        let mut state = self.state.lock();
        state.enter("delete_volume", name)?;
        let claim = state.volumes.get(name);
        if let Some(claim) = claim.filter(|claim| claim.metadata.uid.as_deref() == Some(uid)) {
            refuse_changed(claim, version)?;
        }
        remove(&mut state.volumes, name, uid);
        Ok(())
    }

    async fn secret(&self, name: &str) -> Result<Option<Secret>, ClusterError> {
        let mut state = self.state.lock();
        state.enter("secret", name)?;
        if state.has_left("secret", name) {
            state.secrets.remove(name);
        }
        Ok(state.secrets.get(name).cloned())
    }

    async fn create_secret(&self, secret: &Secret) -> Result<(), ClusterError> {
        self.delay("create_secret").await;
        let mut state = self.state.lock();
        let name = secret.name_any();
        state.enter("create_secret", &name)?;
        refuse_existing(&state.secrets, &name)?;
        let metadata = state.stored(&secret.metadata);
        let secret = Secret {
            metadata,
            ..secret.clone()
        };
        state.secrets.insert(name, secret);
        Ok(())
    }

    async fn exec(
        &self,
        pod: &str,
        command: SandboxCommand<'_>,
    ) -> Result<SandboxOutput, ClusterError> {
        let mut state = self.state.lock();
        state.execs.push(FakeExec {
            pod: pod.to_string(),
            script: command.script.to_string(),
            stdin: command.stdin.map(str::to_string),
            timeout: command.timeout,
        });
        state.enter("exec", pod)?;
        let found = state.pods.get(pod);
        if !found.is_some_and(|pod| matches!(progress(pod), Progress::Running)) {
            let reason = format!("pod `{pod}` does not run");
            return Err(ClusterError::NotStarted(reason));
        }
        state.results.pop_front().unwrap_or_else(|| {
            Ok(SandboxOutput {
                exit_code: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        })
    }
}

/// Fails when `name` is taken, as a cluster does.
fn refuse_existing<K>(objects: &BTreeMap<String, K>, name: &str) -> Result<(), ClusterError> {
    if objects.contains_key(name) {
        return Err(ClusterError::Rejected(format!("`{name}` already exists")));
    }
    Ok(())
}

/// Fails when `version` is given and is not that of `claim`.
fn refuse_changed(
    claim: &PersistentVolumeClaim,
    version: Option<&str>,
) -> Result<(), ClusterError> {
    if version.is_some() && claim.metadata.resource_version.as_deref() != version {
        let name = claim.name_any();
        return Err(ClusterError::Rejected(format!("`{name}` has changed")));
    }
    Ok(())
}

/// Removes the object called `name` if its UID is `uid`.
fn remove<K: kube::Resource>(objects: &mut BTreeMap<String, K>, name: &str, uid: &str) {
    if objects
        .get(name)
        .is_some_and(|object| object.meta().uid.as_deref() == Some(uid))
    {
        objects.remove(name);
    }
}

/// The objects that have every `key=value` label of `selector`.
fn selected<K: kube::Resource + Clone>(objects: &BTreeMap<String, K>, selector: &str) -> Vec<K> {
    let wanted: Vec<(&str, &str)> = selector
        .split(',')
        .filter_map(|label| label.split_once('='))
        .collect();
    let matches = |object: &&K| {
        wanted
            .iter()
            .all(|(key, value)| object.labels().get(*key).map(String::as_str) == Some(*value))
    };
    objects.values().filter(matches).cloned().collect()
}
