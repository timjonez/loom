use crate::plugin::TrackerPlugin;
use std::sync::Arc;

/// The tracker plugins available to Loom, in display order.
#[derive(Clone, Default)]
pub struct TrackerRegistry {
    plugins: Vec<Arc<dyn TrackerPlugin>>,
}

impl TrackerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Panics if a plugin with the same id is already registered.
    pub fn register(&mut self, plugin: impl TrackerPlugin + 'static) {
        assert!(
            self.get(plugin.id()).is_none(),
            "tracker plugin `{}` registered twice",
            plugin.id()
        );
        self.plugins.push(Arc::new(plugin));
    }

    pub fn with(mut self, plugin: impl TrackerPlugin + 'static) -> Self {
        self.register(plugin);
        self
    }

    pub fn plugins(&self) -> &[Arc<dyn TrackerPlugin>] {
        &self.plugins
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn TrackerPlugin>> {
        self.plugins.iter().find(|p| p.id() == id)
    }

    pub fn position(&self, id: &str) -> Option<usize> {
        self.plugins.iter().position(|p| p.id() == id)
    }

    /// The plugin's name, or `id` itself for tickets from an unregistered plugin.
    pub fn name<'a>(&'a self, id: &'a str) -> &'a str {
        self.get(id).map(|p| p.name()).unwrap_or(id)
    }
}

impl std::fmt::Debug for TrackerRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.plugins.iter().map(|p| p.id()))
            .finish()
    }
}
