//! A task owns its completion channel. Indexes never own a task and late
//! completions can only remove the exact task that created them.
use super::{Flight, HashMap, Uuid, Waiter};
use crate::storage::originals::ContentKey;

#[derive(Clone, Hash, PartialEq, Eq)]
pub(super) struct DownloadKey(pub ContentKey, pub u32);

#[derive(Default)]
pub(super) struct Registry {
    tasks: HashMap<Uuid, Flight>,
    ordinary: HashMap<String, Uuid>,
    refresh: HashMap<String, Uuid>,
    content: HashMap<DownloadKey, Uuid>,
}

impl Registry {
    pub(super) fn interruptible(&self, identity: &super::BodyIdentity) -> Option<String> {
        self.iter()
            .find(|(_, flight)| {
                flight.interruptible
                    && flight.token.identity.message_id != identity.message_id
                    && flight.token.identity.account_id == identity.account_id
            })
            .map(|(id, _)| id.clone())
    }
    fn slots(&self, force: bool) -> &HashMap<String, Uuid> {
        if force { &self.refresh } else { &self.ordinary }
    }
    pub(super) fn get(&self, id: &str) -> Option<&Flight> {
        self.tasks.get(self.ordinary.get(id)?)
    }
    pub(super) fn get_mut(&mut self, id: &str) -> Option<&mut Flight> {
        self.lookup(id, false)
    }
    pub(super) fn lookup(&mut self, id: &str, force: bool) -> Option<&mut Flight> {
        let task = *self.slots(force).get(id)?;
        self.tasks.get_mut(&task)
    }
    pub(super) fn task_mut(&mut self, id: Uuid) -> Option<&mut Flight> {
        self.tasks.get_mut(&id)
    }
    pub(super) fn owns(&self, id: Uuid) -> bool {
        self.tasks.contains_key(&id)
    }
    pub(super) fn values(&self) -> impl Iterator<Item = &Flight> {
        self.tasks.values()
    }
    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &Flight)> {
        self.ordinary
            .iter()
            .filter_map(|(id, task)| Some((id, self.tasks.get(task)?)))
    }
    pub(super) fn dependency(&mut self, key: &DownloadKey, foreground: bool) -> Option<Waiter> {
        let flight = self.tasks.get_mut(self.content.get(key)?)?;
        if foreground {
            flight.interruptible = false;
        }
        Some(flight.result.subscribe())
    }
    pub(super) fn insert(&mut self, flight: Flight) {
        let token = &flight.token;
        let slots = if token.force_reload {
            &mut self.refresh
        } else {
            &mut self.ordinary
        };
        let replaced = slots.insert(token.identity.message_id.clone(), token.id);
        debug_assert!(replaced.is_none());
        if let Some(key) = &token.content {
            self.content.entry(key.clone()).or_insert(token.id);
        }
        self.tasks.insert(token.id, flight);
    }
    pub(super) fn remove(&mut self, id: &str) -> Option<Flight> {
        self.remove_slot(id, false)
    }
    pub(super) fn remove_slot(&mut self, id: &str, force: bool) -> Option<Flight> {
        self.finish(*self.slots(force).get(id)?)
    }
    pub(super) fn finish(&mut self, task: Uuid) -> Option<Flight> {
        let flight = self.tasks.remove(&task)?;
        let token = &flight.token;
        let slots = if token.force_reload {
            &mut self.refresh
        } else {
            &mut self.ordinary
        };
        if slots.get(&token.identity.message_id) == Some(&task) {
            slots.remove(&token.identity.message_id);
        }
        if let Some(key) = &token.content
            && self.content.get(key) == Some(&task)
        {
            self.content.remove(key);
        }
        Some(flight)
    }
    pub(super) fn take_account(&mut self, account: &str) -> Vec<Flight> {
        let tasks = self
            .tasks
            .values()
            .filter(|f| f.token.identity.account_id == account)
            .map(|f| f.token.id)
            .collect::<Vec<_>>();
        tasks
            .into_iter()
            .filter_map(|task| self.finish(task))
            .collect()
    }
    pub(super) fn drain(&mut self) -> impl Iterator<Item = (Uuid, Flight)> {
        self.ordinary.clear();
        self.refresh.clear();
        self.content.clear();
        self.tasks.drain()
    }
    #[cfg(test)]
    pub(super) fn contains_key(&self, id: &str) -> bool {
        self.ordinary.contains_key(id)
    }
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.tasks.is_empty()
            && self.ordinary.is_empty()
            && self.refresh.is_empty()
            && self.content.is_empty()
    }
}
