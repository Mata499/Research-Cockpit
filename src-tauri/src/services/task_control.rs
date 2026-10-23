use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use uuid::Uuid;

#[derive(Default)]
pub struct TaskCoordinator {
    inner: Mutex<TaskRegistry>,
}

#[derive(Default)]
struct TaskRegistry {
    tasks: HashMap<String, TaskEntry>,
    resources: HashMap<String, String>,
}

struct TaskEntry {
    kind: String,
    cancelled: Arc<AtomicBool>,
}

pub struct TaskLease {
    coordinator: Arc<TaskCoordinator>,
    task_id: String,
    resource: String,
    cancelled: Arc<AtomicBool>,
}

impl TaskCoordinator {
    pub fn shared() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn begin(
        self: &Arc<Self>,
        requested_id: Option<String>,
        kind: &str,
        resource: String,
    ) -> Result<TaskLease, String> {
        let task_id = requested_id
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let mut inner = self.inner.lock();
        if inner.tasks.contains_key(&task_id) {
            return Err("任务编号已在运行，请勿重复提交".into());
        }
        if let Some(existing_id) = inner.resources.get(&resource) {
            let existing_kind = inner
                .tasks
                .get(existing_id)
                .map(|entry| entry.kind.as_str())
                .unwrap_or("同类任务");
            return Err(format!(
                "{existing_kind}正在运行，请等待当前任务完成或先取消"
            ));
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        inner.resources.insert(resource.clone(), task_id.clone());
        inner.tasks.insert(
            task_id.clone(),
            TaskEntry {
                kind: kind.to_string(),
                cancelled: cancelled.clone(),
            },
        );
        Ok(TaskLease {
            coordinator: self.clone(),
            task_id,
            resource,
            cancelled,
        })
    }

    pub fn cancel(&self, task_id: &str) -> bool {
        let inner = self.inner.lock();
        let Some(entry) = inner.tasks.get(task_id) else {
            return false;
        };
        entry.cancelled.store(true, Ordering::Release);
        true
    }

    #[cfg(test)]
    fn active_count(&self) -> usize {
        self.inner.lock().tasks.len()
    }
}

impl TaskLease {
    pub fn id(&self) -> &str {
        &self.task_id
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl Drop for TaskLease {
    fn drop(&mut self) {
        let mut inner = self.coordinator.inner.lock();
        inner.tasks.remove(&self.task_id);
        if inner.resources.get(&self.resource) == Some(&self.task_id) {
            inner.resources.remove(&self.resource);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prevents_duplicate_resource_tasks_and_releases_on_drop() {
        let coordinator = TaskCoordinator::shared();
        let first = coordinator
            .begin(Some("task-1".into()), "文件导入", "project:1".into())
            .expect("start first task");
        assert!(coordinator
            .begin(Some("task-2".into()), "文件导入", "project:1".into())
            .is_err());
        assert_eq!(coordinator.active_count(), 1);
        drop(first);
        assert!(coordinator
            .begin(Some("task-2".into()), "文件导入", "project:1".into())
            .is_ok());
    }

    #[test]
    fn cancellation_is_visible_to_the_running_lease() {
        let coordinator = TaskCoordinator::shared();
        let lease = coordinator
            .begin(Some("task-1".into()), "文件导入", "project:1".into())
            .expect("start task");
        assert!(!lease.is_cancelled());
        assert!(coordinator.cancel("task-1"));
        assert!(lease.is_cancelled());
        assert!(!coordinator.cancel("missing"));
    }
}
