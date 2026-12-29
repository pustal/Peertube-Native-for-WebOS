//! Application-owned data for the shared bar. Capture before stepping a frame; paint consumes
//! borrowed strings and never opens the session file or polls the Browse vocabulary.

use crate::screens::registry::HomeTab;
use crate::ui::containers::tabs::StripMember;
use crate::ui::dispatch::STRIP_BASE;
use nj_machine::machine::{FocusKey, Measure};
use crate::ui::widgets::{self, ChromeRead, ProfileChipRead, TabLabels, TopFocus};
use crate::stores::browse::{DirectoryView, SecKind};

#[derive(Default)]
pub(crate) struct ChromeSnapshot {
    tabs_generation: Option<u32>,
    binding: Option<(u32, u32)>,
    playlist_server: Option<crate::catalog::ServerId>,
    tabs_have_playlists: bool,
    /// The current server's Home has an On Now shelf, so it has Live TV ([`Self::note_live_tv`]).
    live_tv: bool,
    tabs_have_live: bool,
    /// The kept instances the strip's instance tabs were built from (Native PeerTube), as
    /// [`instance_tabs`] reads them: a sign-in kept, dropped or switched to rebuilds the strip.
    tabs_instances: Vec<(String, bool)>,
    profile_generation: Option<u32>,
    session_watch: crate::catalog::session::VisibleSessionWatch,
    labels: Vec<String>,
    keys: Vec<u32>,
    widths: Vec<f32>,
    thumb: String,
    initial: std::ffi::CString,
    name: std::ffi::CString,
    name_w: f32,
}

/// The longest an instance tab's name runs before it is cut short, in characters.
const INSTANCE_TAB_CHARS: usize = 18;

/// Native PeerTube's instance tabs, in the order the sign-ins are kept: each one's label (the
/// instance's name, with the account's when two sign-ins share an instance, its address when
/// another instance has the same name) and whether it is the current one. None without the
/// PeerTube backend or a kept sign-in.
fn instance_tabs() -> Vec<(String, bool)> {
    if !crate::peertube::active() {
        return Vec::new();
    }
    let roster = crate::jf::store::roster();
    instance_labels(&roster.users, roster.active)
}

/// [`instance_tabs`] for the sign-ins `users`, `active` the current one's place.
fn instance_labels(users: &[crate::jf::store::Stored], active: Option<usize>) -> Vec<(String, bool)> {
    let name_of = |u: &crate::jf::store::Stored| {
        if u.server_name.is_empty() { host_of(&u.server) } else { u.server_name.clone() }
    };
    users.iter().enumerate().map(|(i, u)| {
        let name = name_of(u);
        // Two sign-ins on one server tell apart by who; two servers that call themselves the
        // same (every fresh install is "PeerTube") by where: the address alone, which the cut to
        // INSTANCE_TAB_CHARS would otherwise lose behind the name.
        let shared = users.iter().filter(|o| o.server == u.server).count() > 1;
        let namesake = users.iter().any(|o| o.server != u.server && name_of(o) == name);
        let label = if shared && !u.user_name.is_empty() {
            format!("{name} \u{b7} {}", u.user_name)
        } else if namesake {
            host_of(&u.server)
        } else {
            name
        };
        let label = if label.chars().count() > INSTANCE_TAB_CHARS {
            format!("{}\u{2026}", label.chars().take(INSTANCE_TAB_CHARS - 1).collect::<String>().trim_end())
        } else {
            label
        };
        (label, active == Some(i))
    }).collect()
}

/// `server` as a person reads it: the address without its scheme or a trailing slash.
fn host_of(server: &str) -> String {
    let rest = server.split_once("://").map_or(server, |(_, rest)| rest);
    rest.trim_end_matches('/').to_owned()
}

impl ChromeSnapshot {
    pub(crate) fn refresh(&mut self, measure: &dyn Measure, directory: DirectoryView<'_>) {
        self.refresh_with_profile(measure, directory, None);
    }

    pub(crate) fn refresh_with_profile(&mut self, measure: &dyn Measure, directory: DirectoryView<'_>,
        captured: Option<(&crate::catalog::session::CurrentProfile, &crate::catalog::session::Session)>) {
        // A replay publishes its own captured Plex session. Only an authenticated, current
        // Jellyfin server can supply this destination. Recheck on a new slot, token or profile.
        let client = if captured.is_none() { crate::catalog::client_opt() } else { None };
        let binding = client.map(|c| (c.instance_gen(), c.token_gen()));
        if self.binding != binding {
            self.playlist_server = client.filter(|c| c.jf().is_some() && crate::jf::store::current()
                .is_some_and(|u| u.server == c.origin().server_url() && !u.token.is_empty() && u.token == c.current_token()))
                .map(|c| c.id());
            self.binding = binding;
        }
        self.refresh_tabs(measure, directory, self.playlist_server.is_some());
        let generation = captured.map_or_else(crate::catalog::session::current_gen, |(profile, _)| profile.generation);
        let session_changed = captured.is_none() && self.session_watch.changed();
        if self.profile_generation != Some(generation) || session_changed {
            let current = captured.map_or_else(crate::catalog::session::current, |(profile, _)| profile.user.clone());
            let account = if let Some((_, saved)) = captured { saved.account(current.as_ref()) }
                else { crate::catalog::session::peek().account(current.as_ref()) };
            // A Jellyfin user has no Plex profile thumb; their own picture stands in its place.
            self.thumb = current.map(|user| user.thumb).filter(|thumb| !thumb.is_empty())
                .or_else(|| crate::jf::store::current().map(|user| user.image()))
                .unwrap_or_default();
            let label = crate::screens::account_menu::chip_label(&account);
            let initial = account.name.as_deref().and_then(|name| name.chars().next())
                .map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            (self.initial, self.name, self.name_w) =
                widgets::profile_chip_text(&label, &initial, measure);
            self.profile_generation = Some(generation);
        }
    }

    fn refresh_tabs(&mut self, measure: &dyn Measure, directory: DirectoryView<'_>, playlists: bool) {
        let generation = directory.tabs_gen();
        // Live TV is a Jellyfin destination like Playlists: it needs the same signed-in server.
        let live = self.live_tv && playlists;
        let instances = instance_tabs();
        if self.tabs_generation != Some(generation) || self.tabs_have_playlists != playlists
            || self.tabs_have_live != live || self.tabs_instances != instances {
            self.labels.clear();
            self.keys.clear();
            self.labels.push(nj_platform::i18n::msg::browse_chrome_home().into());
            self.keys.push(HomeTab::Home.strip_elem());
            for i in 0..directory.tab_count() {
                let Some(kind) = directory.tab_kind(i) else { continue };
                self.labels.push(match kind {
                    SecKind::Movie => nj_platform::i18n::msg::browse_kind_movies(),
                    SecKind::Show => nj_platform::i18n::msg::browse_kind_tv_shows(),
                    SecKind::Other => nj_platform::i18n::msg::browse_kind_others(),
                }.into());
                self.keys.push(HomeTab::library(kind).strip_elem());
            }
            if live {
                self.labels.push(nj_platform::i18n::msg::widgets_player_live_tv().into());
                self.keys.push(HomeTab::LiveTv.strip_elem());
            }
            if playlists {
                // PeerTube's playlists are a library of their own (and a visitor has none), so it
                // gets no Playlists tab; Favourites stays.
                if !crate::peertube::active() {
                    self.labels.push(nj_platform::i18n::msg::jellyfin_playlist_title().into());
                    self.keys.push(HomeTab::Playlists.strip_elem());
                }
                // Favourites is the same signed-in server's; with none, the page says so itself.
                self.labels.push(nj_platform::i18n::msg::jellyfin_favourites_title().into());
                self.keys.push(HomeTab::Favourites.strip_elem());
            }
            // Native PeerTube: a tab for every kept instance (the current one marked), then *Add
            // instance* — the web app's sidebar tabs, along the bar. Before Search, which the
            // strip always draws last, as its icon.
            if !instances.is_empty() {
                for (i, (label, current)) in instances.iter().enumerate() {
                    self.labels.push(if *current { format!("\u{2022} {label}") } else { label.clone() });
                    self.keys.push(HomeTab::Instance(i as u8).strip_elem());
                }
                if instances.len() < crate::jf::store::MAX_USERS {
                    self.labels.push("+".into());
                    self.keys.push(HomeTab::AddInstance.strip_elem());
                }
            }
            self.tabs_instances = instances;
            self.labels.push(String::new());
            self.keys.push(HomeTab::Search.strip_elem());
            self.widths = widgets::tab_widths(&self.labels, measure);
            self.tabs_generation = Some(generation);
            self.tabs_have_playlists = playlists;
            self.tabs_have_live = live;
        }
    }

    pub(crate) fn playlist_server(&self) -> Option<crate::catalog::ServerId> { self.playlist_server }

    /// Whether the current server has Live TV, as Home's On Now shelf shows it. Read at the next
    /// refresh, which then offers or withdraws the Live TV pill.
    pub(crate) fn note_live_tv(&mut self, on: bool) { self.live_tv = on; }

    /// The server the Live TV tab reads, while it offers one.
    pub(crate) fn live_server(&self) -> Option<crate::catalog::ServerId> {
        self.playlist_server.filter(|_| self.live_tv)
    }

    pub(crate) fn position(&self, tab: HomeTab) -> Option<usize> {
        self.keys.iter().position(|key| *key == tab.strip_elem())
    }

    pub(crate) fn destination(&self, index: usize) -> HomeTab {
        self.keys.get(index).copied().and_then(HomeTab::from_strip_elem).unwrap_or(HomeTab::Home)
    }

    pub(crate) fn labels(&self) -> TabLabels<'_> {
        TabLabels { generation: self.tabs_generation.unwrap_or(0), labels: &self.labels }
    }

    pub(crate) fn library_selection(&self, kind: SecKind) -> u32 {
        self.position(HomeTab::library(kind)).unwrap_or(0) as u32
    }

    pub(crate) fn profile(&self) -> ProfileChipRead<'_> {
        // The avatar is drawn against the BROWSED server, which is read where the chrome is
        // published: the library does not ask which server is current.
        ProfileChipRead { src: crate::catalog::current_server().raw(), thumb: &self.thumb,
            initial: &self.initial, name: &self.name, name_w: self.name_w }
    }

    pub(crate) fn read(&self, chip_expand: f32) -> ChromeRead<'_> {
        ChromeRead { profile: self.profile(), labels: self.labels(), chip_expand }
    }

    pub(crate) fn focus(&self, focus: Option<FocusKey<u32>>) -> TopFocus {
        match focus.map(|focus| focus.elem) {
            Some(key) if key == STRIP_BASE + 4 => TopFocus::Chip,
            Some(key) => self.keys.iter().position(|&id| id == key).map(TopFocus::Pill).unwrap_or(TopFocus::Away),
            None => TopFocus::Away,
        }
    }

    /// `scroll` is the shared strip's current offset (`StripRender::scroll_pos`, owned by
    /// `app::bridge::Bridge`) — a parameter because this snapshot holds no `StripRender` of its
    /// own; the `Bridge` methods that call this are the one place both live.
    pub(crate) fn members(&self, selected: i32, focus: Option<FocusKey<u32>>, scroll: f32, out: &mut Vec<StripMember<u32>>) {
        out.clear();
        out.push(StripMember::new(STRIP_BASE + 4, widgets::CHIP_FRAME));
        widgets::tab_members(&self.widths, &self.keys, selected, self.focus(focus), scroll, out);
    }

    #[cfg(test)]
    pub(crate) fn seed_for_test(&mut self, name: &str, initial: &str, labels: &[&str], measure: &dyn Measure) {
        self.tabs_generation = Some(1);
        self.labels = labels.iter().map(|s| (*s).to_owned()).collect();
        self.keys = (0..self.labels.len()).map(|i| STRIP_BASE + i as u32).collect();
        self.widths = widgets::tab_widths(&self.labels, measure);
        self.profile_generation = Some(1);
        self.thumb.clear();
        (self.initial, self.name, self.name_w) =
            widgets::profile_chip_text(name, initial, measure);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stores::browse::{DirectorySnapshot, SectionView, SrcRow};
    use nj_machine::machine::EntryId;

    fn directory(kinds: &[SecKind]) -> DirectorySnapshot {
        DirectorySnapshot::fixture(7, 0, kinds.iter().enumerate().map(|(i, &kind)| SectionView {
            sid: Some(crate::catalog::ServerId::from_raw((i / 2) as u16)),
            key: i as i64 + 1,
            kind,
            row: SrcRow { section: i, title: format!("Library {i}"), pinned: true,
                ..Default::default() },
        }).collect())
    }

    /// The optional clock (`appkit::wall_clock`) sits where the strip never reaches in practice: with
    /// every destination a server can offer, in the shipped faces, in each shipped language.
    #[test]
    fn the_clock_clears_every_languages_full_tab_strip() {
        let measure = nj_base::fontcov::advances::ShippedMeasure;
        let directory = directory(&[SecKind::Movie, SecKind::Show, SecKind::Other]);
        let clock = crate::appkit::wall_clock::plate(&measure);
        for language in nj_platform::i18n::SHIPPED {
            let _l = nj_platform::i18n::language_on_this_thread_for_test(language.clone());
            let mut snapshot = ChromeSnapshot::default();
            snapshot.note_live_tv(true);
            snapshot.refresh_tabs(&measure, directory.view(), true);
            assert_eq!(snapshot.labels.len(), 8, "premise: every pill");
            let mut members = Vec::new();
            snapshot.members(0, None, 0.0, &mut members);
            let right = members.iter().map(|m| m.drawn.x + m.drawn.w).fold(0.0, f32::max) + widgets::TAB_TRACK_PAD;
            assert!(right + crate::ui::theme::space::XS <= clock.x, "{language:?}: the strip ends at {right}, the clock starts at {}", clock.x);
        }
    }

    #[test]
    fn session_refresh_rebuilds_the_profile_chip_without_a_profile_switch() {
        let _serial = nj_base::testlock::serial();
        let _session = crate::catalog::session::TempSession::new("chrome-session-refresh");
        let mut snapshot = ChromeSnapshot::default();
        let directory = directory(&[]);
        crate::catalog::session::install_transient_for_test(true);
        snapshot.refresh(&crate::ui::fixture::FixtureMeasure, directory.view());
        assert_eq!(snapshot.name.to_str().unwrap(), "Sign in");
        crate::catalog::session::save(&crate::catalog::session::Session {
            client_id: "synthetic-client".into(), account_token: "synthetic-token".into(),
            home_users: vec![crate::catalog::session::HomeUserRef {
                title: "Synthetic owner".into(), admin: true, ..Default::default()
            }], ..Default::default()
        });
        snapshot.refresh(&crate::ui::fixture::FixtureMeasure, directory.view());
        assert_eq!(snapshot.name.to_str().unwrap(), "Synthetic owner");
    }

    #[test]
    fn published_bar_focus_uses_destination_identity_not_position() {
        let snapshot = ChromeSnapshot { labels: vec!["Home".into(), "TV Shows".into(), String::new()],
            keys: vec![STRIP_BASE, STRIP_BASE + 2, STRIP_BASE + 3], ..Default::default() };
        let at = |id| Some(FocusKey { entry: EntryId(1), elem: STRIP_BASE + id });
        assert_eq!(snapshot.focus(at(2)), TopFocus::Pill(1));
        assert_eq!(snapshot.focus(at(3)), TopFocus::Pill(2));
        assert_eq!(snapshot.focus(at(1)), TopFocus::Away);
        assert_eq!(snapshot.focus(at(4)), TopFocus::Chip);
        for elem in [0, 1] {
            assert_eq!(snapshot.focus(Some(FocusKey { entry: EntryId(1), elem })), TopFocus::Away);
        }
    }

    #[test]
    fn four_libraries_on_two_servers_publish_two_type_destinations() {
        let directory = directory(&[SecKind::Movie, SecKind::Show, SecKind::Movie, SecKind::Show]);
        let mut snapshot = ChromeSnapshot {
            profile_generation: Some(crate::catalog::session::current_gen()), ..Default::default()
        };
        snapshot.refresh(&crate::ui::fixture::FixtureMeasure, directory.view());
        assert_eq!(snapshot.keys, vec![STRIP_BASE, STRIP_BASE + 1, STRIP_BASE + 2, STRIP_BASE + 3]);
        assert_eq!(&snapshot.labels[..3], &["Home", "Videos", "Channels"]);
        let mut members = Vec::new();
        snapshot.members(0, None, 0.0, &mut members);
        assert_eq!(members.iter().map(|member| member.elem).collect::<Vec<_>>(),
            vec![STRIP_BASE + 4, STRIP_BASE, STRIP_BASE + 1, STRIP_BASE + 2, STRIP_BASE + 3]);
    }

    #[test]
    fn jellyfin_playlists_and_favourites_have_stable_focus_keys_between_the_sections_and_search() {
        let directory = directory(&[SecKind::Show]);
        let mut snapshot = ChromeSnapshot::default();
        let measure = crate::ui::fixture::FixtureMeasure;
        snapshot.refresh_tabs(&measure, directory.view(), true);
        let order = [HomeTab::Home, HomeTab::Shows, HomeTab::Playlists, HomeTab::Favourites, HomeTab::Search];
        assert_eq!(snapshot.keys, order.map(HomeTab::strip_elem));
        assert_eq!(snapshot.labels[2], nj_platform::i18n::msg::jellyfin_playlist_title());
        assert_eq!(snapshot.labels[3], nj_platform::i18n::msg::jellyfin_favourites_title());
        for (i, tab) in order.into_iter().enumerate() {
            assert_eq!(snapshot.position(tab), Some(i));
            assert_eq!(HomeTab::from_strip_elem(tab.strip_elem()), Some(tab));
        }
        // Both are the signed-in Jellyfin server's: without one, neither pill is offered.
        snapshot.refresh_tabs(&measure, directory.view(), false);
        assert_eq!(snapshot.position(HomeTab::Playlists), None);
        assert_eq!(snapshot.position(HomeTab::Favourites), None);
        assert_eq!(snapshot.position(HomeTab::Search), Some(2));
    }

    #[test]
    fn a_server_with_live_tv_gets_a_live_tv_pill_before_playlists() {
        let directory = directory(&[SecKind::Movie]);
        let mut snapshot = ChromeSnapshot::default();
        let measure = crate::ui::fixture::FixtureMeasure;
        snapshot.note_live_tv(true);
        snapshot.refresh_tabs(&measure, directory.view(), true);
        let order = [HomeTab::Home, HomeTab::Movies, HomeTab::LiveTv, HomeTab::Playlists, HomeTab::Favourites,
            HomeTab::Search];
        assert_eq!(snapshot.keys, order.map(HomeTab::strip_elem));
        assert_eq!(snapshot.labels[2], nj_platform::i18n::msg::widgets_player_live_tv());
        assert_eq!(HomeTab::from_strip_elem(HomeTab::LiveTv.strip_elem()), Some(HomeTab::LiveTv));
        // Not without a signed-in Jellyfin server, and not once the On Now shelf is gone.
        snapshot.refresh_tabs(&measure, directory.view(), false);
        assert_eq!(snapshot.position(HomeTab::LiveTv), None);
        snapshot.note_live_tv(false);
        snapshot.refresh_tabs(&measure, directory.view(), true);
        assert_eq!(snapshot.position(HomeTab::LiveTv), None);
    }

    #[test]
    fn libraries_that_are_neither_films_nor_shows_get_an_others_pill_after_tv_shows() {
        let directory = directory(&[SecKind::Other, SecKind::Movie, SecKind::Show]);
        let mut snapshot = ChromeSnapshot::default();
        let measure = crate::ui::fixture::FixtureMeasure;
        snapshot.refresh_tabs(&measure, directory.view(), true);
        let order = [HomeTab::Home, HomeTab::Movies, HomeTab::Shows, HomeTab::Others, HomeTab::Playlists,
            HomeTab::Favourites, HomeTab::Search];
        assert_eq!(snapshot.keys, order.map(HomeTab::strip_elem));
        assert_eq!(snapshot.labels[3], nj_platform::i18n::msg::browse_kind_others());
        assert_eq!(snapshot.library_selection(SecKind::Other), 3);
        for tab in order {
            assert_eq!(HomeTab::from_strip_elem(tab.strip_elem()), Some(tab));
            assert_ne!(tab.strip_elem(), STRIP_BASE + 4, "4 is the account chip's");
        }
        // Without such a library there is no pill, and Movies holds only films.
        let films_and_shows = super::tests::directory(&[SecKind::Movie, SecKind::Show]);
        snapshot.refresh_tabs(&measure, films_and_shows.view(), false);
        assert_eq!(snapshot.position(HomeTab::Others), None);
    }

    #[test]
    fn the_playlists_tab_tracks_the_signed_in_server_across_a_server_change() {
        let _serial = nj_base::testlock::serial();
        let _session = crate::catalog::session::TempSession::new("playlist-tab");
        crate::catalog::reset_servers_for_test();
        let jf = crate::catalog::register_for_test("playlist-jellyfin", "127.0.0.1", 8096, "synthetic-token", "fixture");
        let plex = crate::catalog::register_for_test("playlist-plex", "127.0.0.1", 32400, "fixture-token", "fixture");
        let origin = crate::catalog::client_for(jf).unwrap().origin();
        crate::jf::seat::register_with(origin, Default::default());
        let _signin = crate::jf::preferences::LiveSignInForTest::new(&origin.server_url(), "viewer");
        let mut snapshot = ChromeSnapshot::default();
        let directory = directory(&[]);
        let measure = crate::ui::fixture::FixtureMeasure;
        for (sid, available) in [(jf, true), (plex, false), (jf, true)] {
            assert!(crate::catalog::set_current(sid));
            snapshot.refresh(&measure, directory.view());
            assert_eq!(snapshot.playlist_server(), available.then_some(jf));
            assert_eq!(snapshot.position(HomeTab::Playlists).is_some(), available);
        }
        crate::jf::seat::forget(origin);
        crate::catalog::reset_servers_for_test();
    }

    #[test]
    fn chrome_production_reads_only_its_retained_directory() {
        let src = include_str!("chrome.rs");
        let production = src.split("#[cfg(test)]").next().unwrap();
        assert!(!production.contains("crate::browse::"),
            "Chrome must read only its retained Browse directory");
    }

    #[test]
    fn shared_widgets_read_no_live_application_vocabulary() {
        let src = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/widgets.rs"),
        ).expect("read widgets.rs");
        let live = src.lines().filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>().join("\n");
        for forbidden in ["crate::browse::", "crate::catalog::session::", "crate::screens::"] {
            assert!(!live.contains(forbidden),
                "shared widgets must consume captured app projections, found {forbidden}");
        }
    }

    fn kept(server: &str, name: &str, user: &str) -> crate::jf::store::Stored {
        crate::jf::store::Stored { server: server.into(), server_name: name.into(), user_id: format!("{server}/{user}"),
            user_name: user.into(), ..Default::default() }
    }

    /// One tab per kept sign-in, named for its instance, the current one marked; an instance with
    /// no name yet shows its address.
    #[test]
    fn instance_tabs_name_each_instance_and_mark_the_current_one() {
        let users = [kept("https://tube.example", "Tube", "ana"), kept("https://other.example/", "", "")];
        assert_eq!(instance_labels(&users, Some(1)),
            [("Tube".to_owned(), false), ("other.example".to_owned(), true)]);
        assert!(instance_labels(&[], None).is_empty());
    }

    /// Two accounts on one instance tell apart by the account; two instances with one name (every
    /// fresh install calls itself "PeerTube") by their addresses; a long name is cut short.
    #[test]
    fn instance_tabs_tell_namesakes_apart_and_stay_short() {
        let users = [kept("https://a.example", "Tube", "ana"), kept("https://a.example", "Tube", "bo"),
            kept("https://b.example", "PeerTube", ""), kept("https://c.example", "PeerTube", ""),
            kept("https://d.example", "A very long instance name indeed", "")];
        let labels: Vec<String> = instance_labels(&users, Some(0)).into_iter().map(|(l, _)| l).collect();
        assert_eq!(labels[..4], ["Tube \u{b7} ana", "Tube \u{b7} bo", "b.example", "c.example"]);
        assert_eq!(labels[4], "A very long insta\u{2026}");
        assert!(labels.iter().all(|l| l.chars().count() <= INSTANCE_TAB_CHARS));
    }

    /// Every instance tab and *Add instance* map back to themselves from the strip, clear of the
    /// fixed destinations' keys.
    #[test]
    fn instance_tab_keys_round_trip_through_the_strip() {
        let tabs = (0..crate::jf::store::MAX_USERS as u8).map(HomeTab::Instance).chain([HomeTab::AddInstance]);
        let mut seen = std::collections::BTreeSet::new();
        for tab in tabs {
            let elem = tab.strip_elem();
            assert_eq!(HomeTab::from_strip_elem(elem), Some(tab), "{tab:?}");
            assert!(seen.insert(elem), "{tab:?} shares a key");
            assert_ne!(elem, HomeTab::Search.strip_elem());
            assert_ne!(elem, HomeTab::Home.strip_elem());
        }
    }
}
