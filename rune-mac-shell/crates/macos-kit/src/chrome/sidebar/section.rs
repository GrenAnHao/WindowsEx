use rune::{El, Tx, col};

use crate::motion::{MacMotion, SPRING_DISCLOSURE};
use crate::theme::MacTheme;

use super::item::MacSidebarItem;
use super::metrics::SidebarRowDensity;
use super::section_header::MacSidebarSectionHeader;

enum SectionEntry {
    Item(Box<MacSidebarItem>),
    Child(El),
}

/// Group of [`MacSidebarItem`]s beneath a hover-revealed [`MacSidebarSectionHeader`].
pub struct MacSidebarSection {
    key: String,
    header: MacSidebarSectionHeader,
    collapsed: bool,
    first_section: bool,
    density: SidebarRowDensity,
    window_active: bool,
    entries: Vec<SectionEntry>,
}

impl MacSidebarSection {
    pub fn new(title: impl Into<String>) -> Self {
        let title_s = title.into();
        Self {
            key: title_s.clone(),
            header: MacSidebarSectionHeader::new(title_s),
            collapsed: false,
            first_section: true,
            density: SidebarRowDensity::Medium,
            window_active: true,
            entries: Vec::new(),
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self.header = self.header.collapsed(collapsed);
        self
    }

    /// Configures `First Section = True / False` dual-state header height (`19/34`, `22/39`, `25/43`).
    pub fn first_section(mut self, first: bool) -> Self {
        self.first_section = first;
        self.header = self.header.first_section(first);
        self
    }

    pub fn density(mut self, density: SidebarRowDensity) -> Self {
        self.density = density;
        self.header = self.header.density(density);
        self
    }

    pub fn window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    pub fn count(mut self, count: usize) -> Self {
        self.header = self.header.count(count);
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.header = self.header.trailing(el);
        self
    }

    pub fn reveal_chevron(mut self, reveal: bool) -> Self {
        self.header = self.header.reveal_chevron(reveal);
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.header = self.header.on_toggle(f);
        self
    }

    pub fn item(mut self, item: MacSidebarItem) -> Self {
        self.entries.push(SectionEntry::Item(Box::new(item)));
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = MacSidebarItem>) -> Self {
        for it in items {
            self.entries.push(SectionEntry::Item(Box::new(it)));
        }
        self
    }

    pub fn child(mut self, el: El) -> Self {
        self.entries.push(SectionEntry::Child(el));
        self
    }

    pub fn build(self, theme: &MacTheme) -> El {
        let disc_spring = MacMotion::resolve(SPRING_DISCLOSURE, theme.reduce_motion);
        let density = self.density;
        let window_active = self.window_active;
        let mut s = col()
            .key(self.key)
            .role("group")
            .w_full()
            .gap(0.0)
            .motion(disc_spring)
            .child(self.header.first_section(self.first_section).build(theme));
        if !self.collapsed {
            let built_rows = self.entries.into_iter().map(|e| match e {
                SectionEntry::Item(it) => it
                    .density(density)
                    .window_active(window_active)
                    .build(theme),
                SectionEntry::Child(el) => el,
            });
            s = s.children(built_rows);
        }
        s
    }
}
