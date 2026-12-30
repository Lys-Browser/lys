//! Browser state and the events that change it.
mod access;
mod account;
mod actions;
mod arrange;
mod aside;
mod commands;
mod data;
mod frame;
mod library;
mod pages;
mod panel;
mod popups;
mod previews;
mod privacy;
mod site;
mod spaces;
mod split;
mod sync;
mod tabs;
mod tasks;
mod tools;
mod ui;

use crate::{
    blocker::BLOCKER,
    colors::{self, DEFAULT_HUE, Theme, colorref},
    draw::*,
    engine::{self, Page, PermissionRequest, Profile, SavedPermission},
    extensions::{Extension, Pending},
    feeds::Feed,
    i18n::{self, t},
    import::Imported,
    links,
    motion::{self, Motion},
    notifications::{self, Shown},
    passwords, pdf, profiles, shortcuts,
    store::{self, *},
    taskbar,
    translate::{self, Translator},
    webtools::PageMenu,
    window,
};
pub use access::{GROUPS, Node, Role};
pub use account::Reply;
pub use actions::MenuEntry;
use aside::Side;
pub use aside::{Player, PlayerKey};
pub use data::{Changes, Closed, Data};
use data::{Download, Lingering, default_space};
use frame::{Peek, Strip};
use panel::{Install, Panel};
pub use popups::{BAR_HEAD, PopoverKind};
use popups::{BarMode, CommandBar, Popover};
pub use previews::PICTURE_WIDTH;
use previews::{Preview, RecentTabs};
use serde::Deserialize;
use site::{Insecure, Offer, SentLogin, SiteDetails};
pub use spaces::SpaceChange;
use spaces::{Asking, DeletedSpace, Service, Swipe};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    hash::{Hash, Hasher},
    rc::Rc,
    time::{Duration, Instant},
};
pub use sync::Known;
pub use tools::Tool;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{
        Direct2D::{Common::D2D1_COLOR_F, ID2D1Bitmap},
        Gdi::{
            CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, HRGN, InvalidateRect, RGN_AND, RGN_OR,
            SetWindowRgn,
        },
    },
    UI::{Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
};

/// Drawn natively, so an empty tab needs no web engine.
const HOME_URL: &str = "nav:home";
/// Enough for a large screen, without the weight of the original photo.
pub const HOME_PICTURE_WIDTH: u32 = 2560;
const SETTINGS_URL: &str = "nav:settings";
const HISTORY_URL: &str = "nav:history";
const DOWNLOADS_URL: &str = "nav:downloads";
const FAVORITES_URL: &str = "nav:favorites";
const READING_URL: &str = "nav:reading";
const TASKS_URL: &str = "nav:tasks";
/// Only opened from a PDF file, and never saved.
const PDF_URL: &str = "nav:pdf";
const LEGAL_URL: &str = "nav:legal";
const WELCOME_URL: &str = "nav:welcome";
const NEWS_URL: &str = "nav:news";
/// The news page opens when this differs from the version of the last launch.
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Only shows in the panel beside the page.
const LIBRARY_URL: &str = "nav:library";
const MAX_DOWNLOADS: usize = 200;
const MAX_CLOSED_TABS: usize = 100;
const MAX_SPACES: usize = 12;
const SPACE_ICONS: [&str; 10] = [
    "\u{E80F}", "\u{E821}", "\u{E8B7}", "\u{EB51}", "\u{E7FC}", "\u{E8D6}", "\u{E7BE}", "\u{E943}", "\u{E7BF}",
    "\u{E774}",
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    NewTab,
    NewWindow,
    NewPrivateWindow,
    Quit,
    FocusAddress,
    /// Types in the search field of a new tab.
    FocusSearch,
    Home,
    CloseTab(u64),
    CloseActive,
    ReopenClosed,
    Select(u64),
    SelectNth(usize),
    Cycle(i32),
    /// Moves the keyboard between the page, the address and the tabs.
    FocusPart(i32),
    ToggleSidebar,
    TogglePin(u64),
    /// Pins a tab in its space, or lets it go.
    ToggleKeep(u64),
    /// Opens a pinned tab at its original address again.
    ResetTab(u64),
    /// Makes the current address of a pinned tab the original one.
    KeepAddress(u64),
    RenameTab(u64),
    RenameFolder(u64),
    CloseSelected,
    CloseOthers(u64),
    CloseBelow(u64),
    CloseDuplicates,
    CloseUnpinned,
    MoveActive(i32),
    /// Puts a tab, or all the selected ones, in a new folder.
    FolderWith(u64),
    /// Inside another folder, or zero.
    NewFolder(u64),
    NewLiveFolder(u64),
    ToggleFolder(u64),
    RefreshFolder(u64),
    /// Removes a folder and keeps its tabs.
    Ungroup(u64),
    CloseFolder(u64),
    MoveToFolder(u64, u64),
    MoveFolder(u64, u64),
    /// Shows a tab beside the active one.
    SplitWith(u64),
    SplitSelected,
    /// Opens a new tab beside the active one.
    SplitNew,
    ArrangeSplit(SplitLayout),
    LeaveSplit(u64),
    Unsplit(u64),
    CloseGlance,
    OpenGlance,
    SplitGlance,
    /// From a small window to the last normal one.
    OpenInMain,
    Unload(u64),
    ToggleMute(u64),
    Duplicate(u64),
    MoveTo(u64, usize),
    SwitchSpace(usize),
    CycleSpace(i32),
    NewSpace,
    DeleteSpace(usize),
    MoveSpace(usize, usize),
    /// Opens the site of this tab in a space from now on, or no longer.
    SendSite(u64, usize),
    /// Opens the settings of Windows about the default browser.
    ChooseDefault,
    /// Closes the strip that asks about it, for good.
    CloseDefault,
    /// Answers whether this computer can be counted.
    Count(bool),
    /// Restarts Lys on its new version.
    Update,
    /// Closes the strip about this new version.
    CloseUpdate,
    Unlock,
    LockNow,
    ToggleCompact,
    ToggleSidebarSide,
    /// Opens a web panel, or closes it.
    TogglePanel(usize),
    RemovePanel(usize),
    /// Turns a tab into a web panel.
    KeepInPanel(u64),
    CloseAside,
    AsideToTab,
    ReloadAside,
    OpenLibrary,
    Player(PlayerKey),
    ShowPlayer,
    OpenSettings,
    OpenHistory,
    OpenDownloads,
    OpenFavorites,
    OpenReading,
    OpenTasks,
    /// Puts every open tab of the space in a new folder of favorites.
    FavoriteAllTabs,
    Tool(Tool),
    Find,
    /// Whether to go to the next place, or to the previous one.
    FindStep(bool),
    /// Keeps the page of this tab for later, or removes it from the list.
    ToggleReading(u64),
    OpenFavorite(usize),
    OpenFavoriteInTab(usize),
    OpenFolder(usize),
    OpenTile(usize),
    OpenTileInTab(usize),
    AddTile,
    RenameTile(usize),
    RemoveTile(usize),
    /// Opens the settings of the new tab page.
    CustomizeHome,
    RemoveFavorite(usize),
    ToggleFavorite,
    ToggleFavoritesBar,
    ToggleTabsTop,
    OpenDownload(u64),
    /// Takes a download off the list, and keeps its file.
    ForgetDownload(u64),
    /// Uninstalls a site added as an app, by its place in the settings.
    RemoveSiteApp(usize),
    TogglePopover(PopoverKind),
    ToggleBlocker,
    /// Lets the user point at a part of the page, which then stays hidden.
    PickElement,
    /// Shows again what the user hid on this site.
    ShowHidden,
    /// Tabs of this site never sleep, or may sleep again.
    ToggleAwake(u64),
    /// Shows what the site may do, or the question it asks.
    OpenSitePanel,
    /// Whether to allow, and whether to remember it.
    AnswerPermission(bool, bool),
    SetPermission(engine::Permission, Option<bool>),
    AskClearSite,
    ManageProfiles,
    /// Asks the same from outside of the site panel.
    AskClearLocal,
    ClearSite,
    OpenPermissions,
    OpenLogins,
    /// Fills in a sign-in form with this entry of `Data::logins`.
    FillLogin(usize),
    /// Keeps the password that Lys offers to save.
    SaveLogin,
    DismissLogin,
    NeverSaveLogins,
    ManageLogins,
    /// Presses the button of an extension, by its place in `Data::extensions`.
    OpenExtension(usize),
    OpenExtensionOptions(usize),
    /// Shows or hides its button in the toolbar.
    PinExtension(usize),
    ManageExtensions,
    /// Downloads the extension shown by the Chrome Web Store, then asks before adding it.
    GetExtension,
    AddExtension,
    RefuseExtension,
    FullScreen,
    Back,
    Forward,
    Reload,
    /// Opens or searches what was copied.
    PasteAndGo,
    /// Copies the address of a tab without its trackers.
    CopyCleanLink(u64),
    /// Darkens the site or leaves it as it is, when Lys darkens those without a dark theme.
    ToggleSiteDarkening,
    SetTheme(&'static str),
    /// Switches a setting on or off, by its name in `Settings`.
    ToggleSetting(&'static str),
    /// Opens the settings on the one with this title.
    ShowSetting(&'static str),
    /// Sends the tab to the computer with this number.
    SendTab(u64, i64),
    ShareSpace(usize),
    ShareFolder(u64),
    /// Shares the split view of this tab.
    ShareSplit(u64),
}

pub enum Event {
    EnvironmentReady(Option<ICoreWebView2Environment>),
    ControllerReady(u64, Option<ICoreWebView2Controller>),
    TitleChanged(u64, String),
    UrlChanged(u64, String),
    /// This address belongs to the space with this id.
    Routed(u64, u64, String),
    LoadStarted(u64),
    ContentLoading(u64),
    LoadFinished(u64, bool),
    IconReceived(u64, String, Vec<u8>),
    DefaultIconReceived(Vec<u8>),
    AudioChanged(u64, bool),
    /// Frame, camera and microphone.
    /// What one frame of the page uses: the camera, the microphone, and so on.
    MediaChanged(u64, u32, u8),
    PlayerChanged(u64, Option<Player>),
    InputStarted(u64),
    /// Memory and processor time of each process.
    Measured(Vec<crate::usage::Process>),
    TabTask(u64, tasks::TabTask),
    /// Closes everything, then opens it again.
    Restart,
    /// Closes everything, installs the new version, then opens it.
    Update,
    /// Looks for a new version, asked by this settings page.
    CheckUpdate(u64),
    UpdateFound(Option<u64>, Result<crate::updates::Found, ()>),
    /// Closes everything, then puts this backup back.
    Restore(serde_json::Value),
    /// Only the engine starts again, asked by this tab. The windows stay.
    RestartEngine(u64),
    /// The blocker stopped something in this page.
    Blocked(u64),
    /// The page was about to open an address with trackers. This one has none.
    LinkCleaned(u64, String),
    /// Selector of what the user wants to hide, or nothing when they gave up.
    ElementPicked(u64, Option<String>),
    LoginFocused(u64),
    /// The user sent a form with this name and password.
    LoginSent(u64, String, String),
    /// The form of the last `LoginSent` is gone, so the site accepted it.
    SignedIn(u64),
    /// The engine has deleted the passwords that Lys took over.
    PasswordsMoved,
    /// Answer of Windows Hello, `None` when this computer does not have it.
    Verified(u64, Option<bool>),
    ExtensionsRead(u64, Vec<Extension>),
    ExtensionFailed(u64),
    /// The button of the store was pressed.
    ExtensionWanted(u64),
    /// The store shows themes, or stopped showing them.
    ThemesShown(u64, bool),
    /// The store asks to remove this extension.
    ExtensionUnwanted(u64, String),
    /// The question about removing an extension was closed.
    RemovalClosed,
    ExtensionReceived(u64, Result<Pending, &'static str>),
    /// Folder of an extension that the user made.
    ExtensionPicked(String),
    ExtensionLoaded(u64, Result<Pending, &'static str>),
    /// What the page of a site to install says about its icons, and what its manifest says.
    IconsListed(u64, String, String),
    /// Address, name and icon of a site to install.
    SiteIcon(u64, String, String, Vec<Vec<u8>>),
    PanelWindow(u64, i64),
    PanelMessage(u64, String),
    PanelDismissed,
    PermissionRequested(u64, PermissionRequest),
    PermissionsRead(u64, Vec<SavedPermission>),
    CookiesCounted(u64, usize),
    SiteCleared(u64),
    BadCertificate(u64, String),
    /// A page without encryption was stopped by the HTTPS-only mode.
    InsecurePage(u64, String),
    /// What to tell about it, or nothing when the page of the engine says more.
    SiteUnreachable(u64, &'static str),
    /// The page that crashed opens again.
    LoadAgain(u64),
    PageMenu(u64, PageMenu),
    /// The search in the page has a new count or place.
    Found(u64),
    ZoomChanged(u64, f64),
    /// Part of the window to capture, in CSS pixels.
    AreaChosen(u64, [f32; 4]),
    /// A PNG picture of the page.
    Captured(u64, Option<Vec<u8>>),
    FileSaved(u64, Option<String>),
    ReaderChanged(u64, String),
    /// Language of a page that the user wants to translate.
    LanguageFound(u64, String),
    TextsToTranslate(u64, serde_json::Value),
    Translated(u64, serde_json::Value),
    /// Both languages, and how their download goes.
    LanguageStep(u64, String, String, translate::Step),
    /// Icon and name of a short text to show.
    Told(u64, &'static str, &'static str),
    /// The page of a tab is a PDF file.
    PdfShown(u64),
    /// A PDF file to write on, from this tab.
    PdfRead(u64, Option<Vec<u8>>),
    PdfAnswered(u64, pdf::Answer),
    /// Opens a site in a window of its own.
    OpenApp(String),
    /// Whether the user opens the page without encryption anyway.
    InsecureAnswer(u64, bool),
    NothingBefore(u64),
    NotificationReceived(u64, notifications::Message),
    /// The user clicked the notification with this number.
    NotificationClicked(u64),
    NotificationClosed(u64),
    /// The site takes it back.
    NotificationWithdrawn(u64),
    /// The place of the file must be picked first.
    DownloadAsked(u64, engine::AskedDownload),
    DownloadRefused(u64),
    DownloadStarted(u64, ICoreWebView2DownloadOperation),
    DownloadChanged(u64),
    DownloadCheck(u64),
    DownloadKept(u64, bool),
    FolderPicked(String),
    PasswordsPicked(String),
    /// Whether the picture of the new tab page could be read.
    HomePicture(u64, bool),
    Imported(u64, Imported),
    DataCleared(u64),
    PageFullScreen(u64, bool),
    Suspended(u64, bool),
    PopupRequested(u64, ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral, bool),
    PageCrashed(u64),
    EngineCrashed,
    PageFocused(u64),
    /// The Tab key went past the last element of the page, or before the first one.
    PageLeft(u64, bool),
    /// Opens a link beside its page, or over it.
    LinkOpened(u64, String, LinkPlace),
    /// Small picture of a page, for its preview.
    PreviewTaken(u64, Vec<u8>),
    FeedRead(u64, Option<Feed>),
    /// Suggestions of the search engine for this text.
    Suggested(String, Vec<String>),
    Action(Action),
    PageMessage(u64, String),
    OpenUrl(String),
    OpenPage(&'static str),
    LeaveSmall,
    /// Brings a window to the front.
    Show,
    NewWindow(bool),
    ReopenWindow(SavedWindow),
    /// The tab goes to the given window, or to a new one, at this point of the screen.
    MoveTab(u64, Option<HWND>, (i32, i32)),
    /// Closes every window and keeps them for the next start.
    Quit,
    /// Deletes the whole profile, then opens Lys again.
    Erase,
    /// Exchanges changes with the server of the account without waiting.
    SyncNow,
    /// Number of this computer, and what the exchange gave.
    Synced(i64, Box<crate::account::Answer<crate::sync::Outcome>>),
    /// Answer to a question of this settings page, or of a menu when it is zero.
    AccountAnswer(u64, &'static str, crate::account::Answer<Reply>),
    /// Adds what this shared link has.
    SharedLink(u64, String),
    /// The notification of a tab sent by another computer was clicked.
    SentClicked(u64),
    WindowActive,
    /// Sends everything Lys stores to this settings page.
    Export(u64),
    BarInput,
    BarKey(u16),
    BarDismissed,
    BarMouse(f32, f32, bool),
    PopoverKey(u16),
    PopoverDismissed,
    PopoverMouse((f32, f32), bool),
    PopoverWheel((f32, f32), f32),
}
impl Event {
    /// Tab that the event is about.
    fn tab(&self) -> Option<u64> {
        match self {
            Event::ControllerReady(id, _)
            | Event::TitleChanged(id, _)
            | Event::UrlChanged(id, _)
            | Event::Routed(id, ..)
            | Event::LoadStarted(id)
            | Event::ContentLoading(id)
            | Event::LoadFinished(id, _)
            | Event::IconReceived(id, ..)
            | Event::AudioChanged(id, _)
            | Event::MediaChanged(id, ..)
            | Event::LoginFocused(id)
            | Event::LoginSent(id, ..)
            | Event::SignedIn(id)
            | Event::Verified(id, _)
            | Event::ExtensionsRead(id, _)
            | Event::ExtensionFailed(id)
            | Event::ExtensionWanted(id)
            | Event::ThemesShown(id, _)
            | Event::ExtensionUnwanted(id, _)
            | Event::ExtensionReceived(id, _)
            | Event::ExtensionLoaded(id, _)
            | Event::IconsListed(id, ..)
            | Event::SiteIcon(id, ..)
            | Event::PanelWindow(id, _)
            | Event::PanelMessage(id, _)
            | Event::PermissionRequested(id, _)
            | Event::PermissionsRead(id, _)
            | Event::CookiesCounted(id, _)
            | Event::SiteCleared(id)
            | Event::BadCertificate(id, _)
            | Event::InsecurePage(id, _)
            | Event::SiteUnreachable(id, _)
            | Event::LoadAgain(id)
            | Event::PageMenu(id, _)
            | Event::Found(id)
            | Event::ZoomChanged(id, _)
            | Event::AreaChosen(id, _)
            | Event::Captured(id, _)
            | Event::FileSaved(id, _)
            | Event::ReaderChanged(id, _)
            | Event::LanguageFound(id, _)
            | Event::TextsToTranslate(id, _)
            | Event::Translated(id, _)
            | Event::LanguageStep(id, ..)
            | Event::Told(id, ..)
            | Event::SharedLink(id, _)
            | Event::SentClicked(id)
            | Event::PdfShown(id)
            | Event::PdfRead(id, _)
            | Event::PdfAnswered(id, _)
            | Event::InsecureAnswer(id, _)
            | Event::NothingBefore(id)
            | Event::NotificationReceived(id, _)
            | Event::MoveTab(id, ..)
            | Event::InputStarted(id)
            | Event::Blocked(id)
            | Event::TabTask(id, _)
            | Event::LinkCleaned(id, _)
            | Event::ElementPicked(id, _)
            | Event::PlayerChanged(id, _)
            | Event::DownloadAsked(id, _)
            | Event::DownloadRefused(id)
            | Event::DownloadStarted(id, _)
            | Event::Imported(id, _)
            | Event::DataCleared(id)
            | Event::PageFullScreen(id, _)
            | Event::Suspended(id, _)
            | Event::PopupRequested(id, ..)
            | Event::PageCrashed(id)
            | Event::PageMessage(id, _)
            | Event::PageFocused(id)
            | Event::PageLeft(id, _)
            | Event::LinkOpened(id, ..)
            | Event::PreviewTaken(id, _)
            | Event::FeedRead(id, _)
            | Event::Action(Action::CloseTab(id)) => Some(*id),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LinkPlace {
    Split,
    Glance,
    /// A new private window.
    Private,
    /// Copied without its trackers.
    Clipboard,
}

/// Which window handles an event.
#[derive(Clone, Copy)]
pub enum Target {
    /// The window that owns this handle.
    Window(HWND),
    /// The window that holds this tab.
    Tab(u64),
    /// The last one used.
    Front,
    /// The last one used that is not private.
    Normal,
}
thread_local!(static QUEUE: RefCell<VecDeque<(Target, Event)>> = RefCell::default());
pub fn post(e: Event) {
    let target = match &e {
        Event::OpenUrl(_) | Event::OpenPage(_) | Event::Show => Target::Normal,
        e => e.tab().map_or(Target::Front, Target::Tab),
    };
    push(target, e);
}
pub fn post_to(window: HWND, e: Event) {
    push(Target::Window(window), e);
}
pub fn post_normal(e: Event) {
    push(Target::Normal, e);
}
pub fn post_for(tab: u64, e: Event) {
    push(Target::Tab(tab), e);
}
fn push(target: Target, e: Event) {
    QUEUE.with(|f| f.borrow_mut().push_back((target, e)));
    window::wake_ui();
}
pub fn next_event() -> Option<(Target, Event)> {
    QUEUE.with(|f| f.borrow_mut().pop_front())
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Zone {
    Nothing,
    Menu,
    ToggleSidebar,
    /// Under the tabs, next to the spaces.
    Settings,
    Back,
    Forward,
    Reload,
    Address,
    /// Connection of the site, at the start of the address.
    Site,
    /// Saved passwords of the site.
    Logins,
    /// Zoom of the page, when it is not the usual one.
    Zoom,
    /// Shows the video of the page over the other windows.
    Float,
    Shield,
    Star,
    /// Adds the extension shown by the Chrome Web Store.
    Install,
    /// Position in `Data::extensions`.
    Extension(usize),
    MoreExtensions,
    Downloads,
    Minimize,
    Maximize,
    Close,
    Favorite(usize),
    MoreFavorites,
    HomeSearch,
    HomeTile(usize),
    AddTile,
    CustomizeHome,
    /// Position in `ui::LOCAL_TOOLS`.
    Local(usize),
    Pinned(u64),
    SpaceName,
    NewTab,
    Tab(u64),
    CloseTab(u64),
    Sound(u64),
    Folder(u64),
    /// Closes the tabs that are not pinned.
    ClearTabs,
    Space(usize),
    /// Asks for Windows Hello, in the middle of a locked space.
    Unlock,
    /// In the strip over the pages, about the default browser or a new version.
    StripButton,
    StripClose,
    /// In the strip under the pages, which asks whether this computer can be counted.
    CountYes,
    CountNo,
    CountMore,
    Edge,
    /// Position in `ui::TOOLS`.
    Tool(usize),
    /// Position in `Settings::panels`.
    WebPanel(usize),
    AsideReload,
    AsideOpen,
    AsideClose,
    AsideEdge,
    /// What another tab plays.
    Player,
    PlayerKey(PlayerKey),
    /// Opens the player where there is no room for it.
    PlayerMenu,
    /// Arranges the tabs shown together.
    Split,
    /// A part of a split view that has no page yet.
    Pane(u64),
    /// Space between two panes, which moves with the mouse.
    Splitter(usize),
    CloseGlance,
    OpenGlance,
    SplitGlance,
    OpenInMain,
    /// Entries of the other windows, for screen readers.
    PopoverItem(usize),
    Suggestion(usize),
}

impl Zone {
    /// Two numbers that stay the same as long as the element exists.
    pub fn key(self) -> (i32, u32) {
        let mut h = std::hash::DefaultHasher::new();
        self.hash(&mut h);
        let v = h.finish();
        ((v >> 33) as i32, v as u32)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum TabState {
    Awake,
    Asleep,
    Unloaded,
}

pub struct Tab {
    id: u64,
    uid: u64,
    url: String,
    title: String,
    pinned: bool,
    kept: bool,
    space: usize,
    original: String,
    custom_name: String,
    icon: String,
    folder: u64,
    split: u64,
    used: u64,
    /// Shown over this tab, and not listed with the others.
    glance_of: Option<u64>,
    /// The page is the side panel of an extension.
    side: Option<Side>,
    /// JPEG picture of the page.
    preview: Option<Rc<Vec<u8>>>,
    preview_time: Option<Instant>,
    state: TabState,
    page: Option<Page>,
    /// Accounts of `page`.
    profile: Profile,
    creating: bool,
    last_used: Instant,
    audio: bool,
    muted: bool,
    player: Option<Player>,
    /// Last time it started to play.
    played: Option<Instant>,
    /// Camera and microphone used by the page and its frames.
    media: Vec<(u32, u8)>,
    /// Permissions that the page waits for.
    requests: Vec<PermissionRequest>,
    /// Address without encryption, while its encrypted version is tried or the warning is shown.
    insecure: Option<Insecure>,
    /// The store shows themes, which Lys cannot add.
    themes: bool,
    /// It has sent a notification, so it must stay awake for the next ones.
    notifies: bool,
    /// Form that was just sent, until the site accepts it.
    sent: Option<SentLogin>,
    has_input: bool,
    /// Requests stopped since the page opened.
    blocked: u32,
    /// The user is choosing what to hide.
    picking: bool,
    /// Opened to retry a download, so it closes once the file starts coming.
    only_downloads: bool,
    loading: bool,
    opener: Option<u64>,
    popup: Option<(ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2Deferral)>,
    zoom: f64,
    /// Shown as narrow as a phone.
    phone: bool,
    is_pdf: bool,
    /// Languages of the translation, and the site that the user translates.
    translation: Option<[String; 3]>,
}
impl Tab {
    fn new(s: SavedTab) -> Self {
        let pinned = s.pinned || s.kept;
        Tab {
            id: s.id,
            uid: if s.uid == 0 { store::new_uid() } else { s.uid },
            // Earlier versions did not save it.
            original: if pinned && s.original.is_empty() { s.url.clone() } else { s.original },
            url: s.url,
            title: s.title,
            pinned: s.pinned,
            kept: s.kept,
            space: s.space,
            custom_name: s.name,
            icon: s.icon,
            folder: s.folder,
            split: s.split,
            used: if s.used == 0 { store::now() } else { s.used },
            glance_of: None,
            side: None,
            preview: None,
            preview_time: None,
            state: TabState::Unloaded,
            page: None,
            profile: Profile::Shared,
            creating: false,
            last_used: Instant::now(),
            audio: false,
            player: None,
            played: None,
            muted: false,
            media: vec![],
            requests: vec![],
            insecure: None,
            themes: false,
            notifies: false,
            sent: None,
            has_input: false,
            blocked: 0,
            picking: false,
            only_downloads: false,
            loading: false,
            opener: None,
            popup: None,
            zoom: 1.0,
            phone: false,
            is_pdf: false,
            translation: None,
        }
    }
    fn to_saved(&self) -> SavedTab {
        SavedTab {
            id: self.id,
            uid: self.uid,
            url: self.url.clone(),
            title: self.title.clone(),
            pinned: self.pinned,
            kept: self.kept,
            space: self.space,
            original: self.original.clone(),
            name: self.custom_name.clone(),
            icon: self.icon.clone(),
            folder: self.folder,
            split: self.split,
            used: self.used,
        }
    }
    /// Pages made by the browser itself.
    fn is_app_page(&self) -> bool {
        self.url.starts_with("nav:")
    }
    fn is_home(&self) -> bool {
        self.url == HOME_URL
    }
    fn is_site(&self) -> bool {
        self.url.starts_with("http")
    }
    fn name(&self) -> String {
        if !self.custom_name.is_empty() {
            self.custom_name.clone()
        } else if self.is_app_page() {
            t(match self.url.as_str() {
                SETTINGS_URL => "settings",
                HISTORY_URL => "history",
                DOWNLOADS_URL => "downloads",
                FAVORITES_URL => "favorites",
                READING_URL => "reading",
                LEGAL_URL => "legal",
                PDF_URL => "annotate",
                WELCOME_URL => "welcome",
                NEWS_URL => "news",
                LIBRARY_URL => "library",
                TASKS_URL => "task_manager",
                _ => "new_tab",
            })
        } else if !self.title.is_empty() {
            self.title.clone()
        } else if self.url.is_empty() {
            t("new_tab")
        } else {
            host(&self.url).into()
        }
    }
    fn unload(&mut self) {
        self.page = None;
        self.state = TabState::Unloaded;
        (self.creating, self.audio, self.muted, self.has_input, self.loading) = (false, false, false, false, false);
        self.media.clear();
        self.player = None;
        self.requests.clear();
        self.insecure = None;
        self.zoom = 1.0;
    }
    /// What the page uses, such as `tasks::CAMERA`.
    fn media(&self) -> u8 {
        self.media.iter().fold(0, |all, m| all | m.1)
    }
    /// The camera, the microphone or the screen are going out of the computer.
    fn is_recording(&self) -> bool {
        self.media() & (tasks::CAMERA | tasks::MICROPHONE | tasks::SCREEN) != 0
    }
    /// Must stay awake even when it is not shown.
    fn is_busy(&self) -> bool {
        self.side.is_some() || self.audio || self.notifies || !self.requests.is_empty() || self.is_recording()
    }
    pub fn page(&self) -> Option<&Page> {
        self.page.as_ref()
    }
}

/// Window handles created by the `window` module.
pub struct Windows {
    pub main: HWND,
    pub page_host: HWND,
    pub bar: HWND,
    pub edit: HWND,
    pub popover: HWND,
    pub panel: HWND,
    pub glance: HWND,
    pub aside: HWND,
    pub preview: HWND,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Normal,
    Private,
    /// Without a tab list, for links that come from other apps.
    Small,
}

pub struct App {
    /// Holds the shared data only while this window runs.
    pub data: Data,
    /// Keeps no trace of the sites visited in this window.
    pub private: bool,
    /// Has no tab list, and is never saved.
    pub small: bool,
    pub hwnd: HWND,
    page_host: HWND,
    pub glance_hwnd: HWND,
    aside_hwnd: HWND,
    pub preview_hwnd: HWND,
    pub bar_hwnd: HWND,
    pub edit: HWND,
    pub popover_hwnd: HWND,
    pub panel_hwnd: HWND,
    pub dpi: f32,
    d: Rc<Painter>,
    pub canvas: Option<Canvas>,
    pub bar_canvas: Option<Canvas>,
    pub popover_canvas: Option<Canvas>,
    /// Pictures of the extensions, for that window.
    popover_icons: HashMap<String, Option<ID2D1Bitmap>>,
    pub glance_canvas: Option<Canvas>,
    pub preview_canvas: Option<Canvas>,
    /// Right click in a page that waits for a choice.
    waiting_menu: Option<PageMenu>,
    translator: Option<Translator>,
    /// Part of a language that is already downloaded.
    language_received: Option<f32>,
    /// Last text searched in a page.
    find_text: String,
    /// PDF files open to write on them, by tab.
    pdfs: HashMap<u64, std::sync::mpsc::Sender<pdf::Job>>,
    current_space: usize,
    /// Last tab used in each space.
    recent: Vec<u64>,
    /// Id of the current space, once Windows Hello has opened it.
    unlocked: Option<u64>,
    asking: Option<Asking>,
    /// The folder being chosen is for the current space.
    picking_for_space: bool,
    swipe: Swipe,
    /// Side that the tabs of the current space come from.
    came_from: f32,
    /// Place of the space button held by the mouse, where the drag began, and whether it moved.
    pub space_drag: Option<(usize, f32, bool)>,
    /// The same for a site of the new tab page.
    pub tile_drag: Option<(usize, (f32, f32), bool)>,
    tabs: Vec<Tab>,
    folders: Vec<Folder>,
    splits: Vec<Split>,
    active: u64,
    /// Page in the panel beside the others, or zero.
    aside: u64,
    /// Spaces that the library shows now.
    library_sent: String,
    /// Hidden bar that is on screen for now.
    peek: Option<Peek>,
    /// Whether the canvas lets the wallpaper through.
    glass: bool,
    /// Tabs whose page is on screen.
    visible: Vec<u64>,
    /// Tabs chosen with Ctrl or Shift, and the one a range starts from.
    selection: HashSet<u64>,
    anchor: u64,
    /// Last used first.
    usage: Vec<u64>,
    recent_tabs: Option<RecentTabs>,
    preview: Option<Preview>,
    /// Part of the interface that has the keyboard.
    pub focus: Option<Zone>,
    pub hover: Zone,
    /// What the mouse button is held on.
    pub pressed: Zone,
    motion: Motion,
    bar_motion: Motion,
    popover_motion: Motion,
    animated: bool,
    /// Layout of the last frame. Nothing glides when it changes.
    painted: [i32; 8],
    /// Tab, start position along the tab list, and whether it moved.
    pub drag: Option<(u64, f32, bool)>,
    /// Position of a tab dragged from another window, along the tab list.
    pub drop_at: Option<f32>,
    pub resizing: bool,
    /// The same for the panel beside the page.
    pub resizing_aside: bool,
    /// Splitter held by the mouse.
    pub splitting: Option<usize>,
    scroll: f32,
    /// Tabs closed in a private window, forgotten with it.
    private_closed: Vec<Closed>,
    /// Icons seen in a private window, by host.
    private_icons: HashMap<String, Vec<u8>>,
    /// Entries of the favorites bar with their width. A folder is represented by its first favorite.
    favorite_bar: Vec<(usize, f32)>,
    /// Sites shown on the new tab page: favorites first, then frequent sites.
    tiles: Vec<Favorite>,
    pub bar: CommandBar,
    popover: Popover,
    site: SiteDetails,
    panel: Option<Panel>,
    /// Extension whose window has just closed.
    panel_closed: Option<(String, Instant)>,
    install: Option<Install>,
    /// The extension to remove, while Lys asks, and the tab of the store.
    removing: Option<(u64, String)>,
    /// An extension of the user, while the settings ask.
    loaded: Option<Pending>,
    /// The same, while the engine removes it.
    removed: Option<(u64, String)>,
    /// An extension was just added, so the list of them opens.
    just_added: bool,
    /// Password that Lys offers to save.
    offer: Option<Offer>,
    /// On screen or in the list of Windows, with the tab that sent them.
    notifications: Vec<(u64, Shown)>,
    pub fullscreen: bool,
    page_fullscreen: bool,
    dark: bool,
    /// Colors of a Windows contrast theme.
    contrast: Option<Theme>,
    /// Section to show when the settings page loads again.
    settings_section: String,
    /// Nothing was saved yet, so the welcome page opens.
    pub first_run: bool,
    /// The address bar, or Windows Hello for a locked space, opens once the window is on screen.
    greets: bool,
    icon_cache: HashMap<String, Option<ID2D1Bitmap>>,
    /// Picture behind the new tab page, read when it is painted for the first time.
    home_picture: Option<Option<ID2D1Bitmap>>,
}

impl App {
    pub fn new(w: Windows, dpi: f32, d: Rc<Painter>, kind: Kind, s: SavedWindow) -> Self {
        let active = if s.tabs.iter().any(|o| o.id == s.active) { s.active } else { 0 };
        App {
            data: Data::default(),
            private: kind == Kind::Private,
            small: kind == Kind::Small,
            waiting_menu: None,
            translator: None,
            language_received: None,
            find_text: String::new(),
            pdfs: HashMap::new(),
            hwnd: w.main,
            page_host: w.page_host,
            glance_hwnd: w.glance,
            aside_hwnd: w.aside,
            preview_hwnd: w.preview,
            bar_hwnd: w.bar,
            edit: w.edit,
            popover_hwnd: w.popover,
            panel_hwnd: w.panel,
            dpi,
            d,
            canvas: None,
            bar_canvas: None,
            popover_canvas: None,
            popover_icons: HashMap::new(),
            glance_canvas: None,
            preview_canvas: None,
            current_space: s.space,
            recent: s.recent,
            unlocked: None,
            asking: None,
            picking_for_space: false,
            swipe: Swipe::default(),
            came_from: 0.0,
            space_drag: None,
            tile_drag: None,
            tabs: s.tabs.into_iter().map(Tab::new).collect(),
            folders: s.folders,
            splits: s.splits,
            active,
            aside: 0,
            library_sent: String::new(),
            peek: None,
            glass: false,
            visible: vec![],
            selection: HashSet::new(),
            anchor: 0,
            usage: vec![],
            recent_tabs: None,
            preview: None,
            focus: None,
            hover: Zone::Nothing,
            pressed: Zone::Nothing,
            motion: Motion::default(),
            bar_motion: Motion::default(),
            popover_motion: Motion::default(),
            animated: true,
            painted: Default::default(),
            drag: None,
            drop_at: None,
            resizing: false,
            resizing_aside: false,
            splitting: None,
            scroll: 0.0,
            private_closed: vec![],
            private_icons: HashMap::new(),
            favorite_bar: vec![],
            tiles: vec![],
            bar: CommandBar::default(),
            popover: Popover::default(),
            site: SiteDetails::default(),
            panel: None,
            panel_closed: None,
            install: None,
            removing: None,
            loaded: None,
            removed: None,
            just_added: false,
            offer: None,
            notifications: vec![],
            fullscreen: false,
            page_fullscreen: false,
            dark: window::system_uses_dark(),
            contrast: None,
            settings_section: String::new(),
            first_run: false,
            greets: false,
            icon_cache: HashMap::new(),
            home_picture: None,
        }
    }
    /// Second part of `new`, once the shared data is available.
    pub fn opened(&mut self) {
        self.current_space = self.current_space.min(self.data.spaces.len() - 1);
        if self.active_tab().is_some_and(|o| self.is_hidden(o)) {
            self.active = 0;
        }
        self.restore_usage();
        self.measure_favorites();
        self.update_tiles();
        self.refresh_theme();
        self.title();
        self.refresh_feeds();
    }
    /// Opens the first link given at launch, unless something else comes first. The others stay in the list, as only
    /// the page in front loads with the engine.
    pub fn open_first_link(&mut self, urls: &mut Vec<String>) {
        let comes_first = self.first_run || self.is_locked() || self.data.settings.news != VERSION;
        if !comes_first && !urls.is_empty() {
            self.handle(Event::OpenUrl(urls.remove(0)));
        }
    }
    pub fn greet(&mut self) {
        if !window::is_visible(self.hwnd) || !std::mem::take(&mut self.greets) {
            return;
        }
        if self.is_locked() { self.unlock() } else { self.run(Action::NewTab) }
    }
    /// Shows the first page, as soon as the engine is ready. The window may not be on screen yet.
    pub fn start(&mut self) {
        let a = self.active;
        if std::mem::take(&mut self.first_run) {
            self.data.settings.news = VERSION.into();
            self.open_tab(WELCOME_URL);
            return;
        }
        if a != 0 {
            self.select(a);
        } else if self.is_locked() {
            self.greets = true;
        } else if self.small {
            // Its link is on its way.
        } else if self.tabs.is_empty() || self.data.settings.startup == "new" {
            match self.home_page() {
                Some(url) => self.open_tab(&url),
                None => {
                    self.open_tab(HOME_URL);
                    self.greets = true;
                }
            }
        }
        // Once after an update, in a single window.
        if window::is_front(self.hwnd)
            && self.kind() == Kind::Normal
            && self.data.settings.news != VERSION
            && !self.is_locked()
        {
            self.data.settings.news = VERSION.into();
            self.data.dirty = true;
            self.open_app_page(NEWS_URL);
        }
    }
    pub fn kind(&self) -> Kind {
        match (self.private, self.small) {
            (true, _) => Kind::Private,
            (_, true) => Kind::Small,
            _ => Kind::Normal,
        }
    }
    pub fn active_id(&self) -> u64 {
        self.active
    }
    pub fn tab_ids(&self) -> Vec<u64> {
        self.tabs.iter().filter(|o| o.glance_of.is_none()).map(|o| o.id).collect()
    }
    /// Canvases are made again for the new resolution.
    pub fn drop_canvases(&mut self) {
        (self.canvas, self.bar_canvas, self.popover_canvas) = (None, None, None);
        (self.glance_canvas, self.preview_canvas) = (None, None);
    }
    /// Follows the size of the text.
    pub fn rescale(&mut self) {
        window::read_text_size(self.data.settings.text_size);
        let dpi = window::ui_dpi(self.hwnd);
        if dpi != self.dpi {
            self.dpi = dpi;
            self.close_bar();
            self.close_popover();
            self.drop_canvases();
            self.layout();
            self.invalidate();
        }
        let zoom = self.data.settings.text_size as f64 / 100.0;
        for p in self.tabs.iter().filter(|o| o.is_app_page()).filter_map(Tab::page) {
            p.zoom(zoom);
        }
    }
    pub fn window_moved(&mut self) {
        if self.is_finding() {
            window::resize_bar(self);
        }
        for p in self.visible.iter().filter_map(|id| self.index_of(*id)).filter_map(|i| self.tabs[i].page()) {
            unsafe {
                let _ = p.ctl.NotifyParentWindowPositionChanged();
            }
        }
    }
    /// Gives the keyboard to the page on screen, if there is one.
    pub fn focus_shown(&self) {
        if let Some(p) = self.glance().or(self.active_tab()).and_then(Tab::page) {
            p.focus();
        }
    }
    /// Whether the mouse is on something that it can resize, and in which direction.
    pub fn resizes_sideways(&self) -> Option<bool> {
        let over = self.hover == Zone::AsideEdge || self.hover == Zone::Edge && !self.collapsed();
        if self.resizing || self.resizing_aside || over {
            return Some(true);
        }
        let hovered = if let Zone::Splitter(i) = self.hover { Some(i) } else { None };
        let i = self.splitting.or(hovered)?;
        self.splitters().into_iter().find(|s| s.0 == i).map(|s| s.1)
    }
    pub fn is_choosing_recent(&self) -> bool {
        self.recent_tabs.is_some()
    }
    pub fn owns(&self, h: HWND) -> bool {
        let popups = [self.bar_hwnd, self.edit, self.popover_hwnd, self.panel_hwnd, self.preview_hwnd];
        [self.hwnd, self.page_host, self.glance_hwnd, self.aside_hwnd].contains(&h) || popups.contains(&h)
    }
    pub fn has_tab(&self, id: u64) -> bool {
        self.index_of(id).is_some()
    }
    fn take_notification(&mut self, id: u64) -> Option<(u64, Shown)> {
        let i = self.notifications.iter().position(|n| n.1.id == id)?;
        Some(self.notifications.remove(i))
    }
    /// Whether events about this id are for this window.
    pub fn has_page(&self, id: u64) -> bool {
        self.has_tab(id)
            || self.panel.as_ref().is_some_and(|p| p.id == id)
            || self.asking.as_ref().is_some_and(|a| a.id == id)
            || self.folders.iter().any(|f| f.id == id)
    }

    /// What the next start needs to open this window again.
    pub fn to_saved(&self, window: Option<[i32; 4]>, maximized: bool) -> SavedWindow {
        SavedWindow {
            tabs: self
                .tabs
                .iter()
                .filter(|o| !o.url.is_empty() && o.url != PDF_URL && o.glance_of.is_none())
                .map(Tab::to_saved)
                .collect(),
            folders: self.folders.clone(),
            splits: self.splits.clone(),
            space: self.current_space,
            active: self.active,
            recent: self.recent.clone(),
            window,
            maximized,
        }
    }
    /// Takes over from another window that closes: pinned tabs stay open, the others can be reopened.
    pub fn inherit(&mut self, w: SavedWindow) {
        let (pinned, others): (Vec<_>, Vec<_>) = w.tabs.into_iter().partition(|o| o.pinned);
        for o in pinned {
            if !self.tabs.iter().any(|x| x.pinned && x.url == o.url) {
                self.tabs.push(Tab::new(SavedTab { split: 0, ..o }));
            }
        }
        let (kept, others): (Vec<_>, Vec<_>) = others.into_iter().partition(|o| o.kept);
        self.tabs.extend(kept.into_iter().map(|o| Tab::new(SavedTab { split: 0, ..o })));
        self.folders.extend(w.folders.iter().cloned());
        // The window can be opened again, with everything that did not move here.
        let tabs: Vec<_> = others.into_iter().filter(|o| o.url.starts_with("http")).collect();
        if !tabs.is_empty() {
            self.remember_closed(Closed::Window(SavedWindow { tabs, folders: vec![], ..w }));
        }
        self.data.dirty = true;
        self.layout();
        self.invalidate();
    }
    /// Before the window closes: pages that are still downloading go to `Data`.
    pub fn release_downloads(&mut self) {
        for i in 0..self.tabs.len() {
            self.keep_downloading(i);
        }
    }
    /// Gives this window to the hidden pages whose own window is closing.
    pub fn host_downloads(&self) {
        for l in self.data.lingering.iter().filter(|l| l.private == self.private) {
            l.page.set_parent(self.page_host);
        }
    }
    /// The engine stopped. Tabs stay in the list and load again when they are selected.
    pub fn engine_lost(&mut self) {
        self.translator = None;
        self.data.lingering.clear();
        self.data.services.clear();
        self.close_panel();
        self.panel = None;
        for d in &mut self.data.downloads {
            if d.operation.take().is_some() {
                d.saved.state = DownloadState::Stopped;
            }
        }
        for o in &mut self.tabs {
            o.unload();
        }
        self.layout();
        self.invalidate();
    }
    /// Follows what another window has changed.
    pub fn refresh(&mut self, c: &Changes) {
        if let Some(c) = c.spaces {
            self.renumber(c);
        }
        if c.icons {
            self.icon_cache.clear();
        }
        if c.favorites {
            self.measure_favorites();
            self.refresh_lists(FAVORITES_URL);
            self.refresh_lists(READING_URL);
        }
        if c.history {
            self.refresh_lists(HISTORY_URL);
            self.refresh_lists(LIBRARY_URL);
        }
        if c.favorites || c.history || c.settings {
            self.update_tiles();
        }
        if c.settings {
            self.home_picture = None;
            self.rescale();
            self.apply_smartscreen();
            self.refresh_theme();
        }
        if c.extensions {
            self.icon_cache.clear();
            self.send_extensions();
        }
        if c.logins {
            self.send_logins();
        }
        if c.downloads {
            self.refresh_popover();
            self.refresh_lists(DOWNLOADS_URL);
        }
        if c.language {
            self.follow_language();
            self.reload_app_pages();
        } else if c.settings {
            if let Some(id) = self.tabs.iter().find(|o| o.url == SETTINGS_URL).map(|o| o.id) {
                self.load(id);
            }
        }
        if c.theme || c.spaces.is_some() {
            self.refresh_theme();
        }
        self.place_pages();
        self.scroll_by(0.0);
        self.layout();
        self.invalidate();
    }

    // Helpers
    fn dark(&self) -> bool {
        if self.private {
            return true;
        }
        match self.data.settings.theme.as_str() {
            "light" => false,
            "dark" => true,
            _ => self.dark,
        }
    }
    fn theme(&self) -> Theme {
        if let Some(c) = self.contrast {
            return c;
        }
        if self.private {
            return Theme::private();
        }
        let e = &self.data.spaces[self.current_space];
        Theme::new(e.hue, e.intensity, self.dark())
    }
    /// Scheme asked from websites.
    fn color_scheme(&self) -> String {
        if self.private { "dark".into() } else { self.data.settings.theme.clone() }
    }
    pub fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            if self.glance().is_some() {
                let _ = InvalidateRect(Some(self.glance_hwnd), None, false);
            }
        }
    }
    fn is_web_page(&self, id: u64) -> bool {
        self.index_of(id).is_some_and(|i| self.tabs[i].is_site())
    }
    fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|o| o.id == id)
    }
    fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|o| o.id == id)
    }
    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|o| o.id == self.active)
    }
    fn tab_order(&self) -> Vec<u64> {
        self.pinned().chain(self.listed_tabs()).collect()
    }
    pub(crate) fn is_site_allowed(&self) -> bool {
        self.active_tab().is_some_and(|o| self.data.settings.allowed_sites.iter().any(|h| h == host(&o.url)))
    }

    pub fn refresh_theme(&mut self) {
        self.dark = window::system_uses_dark();
        self.follow_battery();
        self.contrast = colors::contrast_theme();
        let (c, s) = (self.color_scheme(), self.dark());
        for p in self.tabs.iter().filter_map(Tab::page) {
            p.theme(&c, s);
        }
        self.apply_darkening();
        self.send_theme(0);
        let glass = self.data.settings.transparent && self.contrast.is_none() && !self.private;
        if glass != self.glass {
            self.glass = glass;
            self.canvas = None;
        }
        window::set_glass(self.hwnd, glass, s);
        window::set_border_color(self.hwnd, colorref(self.theme().surface));
        self.invalidate();
    }

    // Events
    pub fn handle(&mut self, e: Event) {
        match e {
            // These concern the whole app, so the `window` module handles them.
            Event::EnvironmentReady(_)
            | Event::EngineCrashed
            | Event::Show
            | Event::NewWindow(_)
            | Event::ReopenWindow(_)
            | Event::MoveTab(..)
            | Event::Quit
            | Event::LeaveSmall
            | Event::Erase
            | Event::OpenApp(_)
            | Event::SyncNow
            | Event::Synced(..)
            | Event::AccountAnswer(..)
            | Event::Export(_)
            | Event::Restart
            | Event::Update
            | Event::CheckUpdate(_)
            | Event::UpdateFound(..)
            | Event::RestartEngine(_)
            | Event::Restore(_)
            | Event::Measured(_) => {}
            Event::PageFocused(id) => self.page_focused(id),
            Event::PageLeft(id, forward) => self.page_left(id, forward),
            Event::LinkOpened(_, url, LinkPlace::Clipboard) => window::copy_text(self.hwnd, &links::clean(&url)),
            Event::LinkOpened(id, url, place) => self.open_link(id, &url, place),
            Event::PreviewTaken(id, picture) => self.preview_taken(id, picture),
            Event::FeedRead(id, feed) => self.feed_read(id, feed),
            Event::Suggested(text, list) => self.suggested(&text, list),
            Event::ControllerReady(id, c) if self.panel.as_ref().is_some_and(|p| p.id == id) => self.panel_ready(c),
            Event::ControllerReady(id, c) if self.data.services.iter().any(|s| s.id == id) => self.service_ready(id, c),
            Event::ControllerReady(id, c) => {
                self.controller_ready(id, c);
                self.panel_replaced(id);
            }
            Event::TitleChanged(id, s) => {
                if let Some(o) = self.tab_mut(id) {
                    if !o.is_app_page() {
                        o.title = s;
                    }
                }
                if id == self.active {
                    self.title();
                }
                self.data.dirty = true;
            }
            Event::UrlChanged(id, s) => {
                let had_tools = self.has_local_tools();
                if let Some(o) = self.tab_mut(id) {
                    if !o.is_app_page() && s != "about:blank" {
                        o.url = s;
                    }
                }
                if self.has_local_tools() != had_tools {
                    self.layout();
                    self.invalidate();
                }
                self.apply_zoom(id);
                self.data.dirty = true;
            }
            Event::Routed(id, space, url) => self.routed(id, space, url),
            Event::SharedLink(_, url) => self.open_shared(&url),
            Event::SentClicked(id) => {
                window::bring_to_front(self.hwnd);
                self.select(id);
            }
            Event::LoadStarted(id) => {
                if let Some(o) = self.tab_mut(id) {
                    (o.loading, o.has_input, o.notifies, o.is_pdf) = (true, false, false, false);
                    (o.blocked, o.picking) = (0, false);
                    o.media.clear();
                    o.player = None;
                    o.requests.clear();
                }
                if let Some(x) = &mut self.translator {
                    x.cancel(id);
                }
                if id == self.active && self.is_finding() {
                    self.close_bar();
                }
            }
            Event::ContentLoading(id) => {
                if let Some(o) = self.tab_mut(id) {
                    o.themes = false;
                }
                if let Some(p) = self.index_of(id).and_then(|i| self.tabs[i].page()) {
                    p.content_loading();
                }
            }
            Event::LoadFinished(id, ok) => {
                let Some(o) = self.tab_mut(id) else { return };
                o.loading = false;
                if let Some(p) = o.page.as_ref().filter(|_| ok && o.sent.is_some()) {
                    p.run_script(passwords::SIGNED_IN);
                }
                if let Some(p) = o.page.as_ref().filter(|_| ok && o.is_site()) {
                    p.ask("document.contentType==='application/pdf'", move |v| {
                        if v == true {
                            post(Event::PdfShown(id));
                        }
                    });
                }
                if ok {
                    o.only_downloads = false;
                    // The warning of the HTTPS-only mode is not a visit.
                    if o.insecure.is_some() && !o.url.starts_with("https:") {
                        return;
                    }
                    o.insecure = None;
                }
                let (url, title) = (o.url.clone(), o.title.clone());
                if ok {
                    self.go_on_translating(id);
                }
                if ok && url.starts_with("http") && !self.private {
                    let count = self
                        .data
                        .history
                        .iter()
                        .position(|v| v.url == url)
                        .map_or(0, |i| self.data.history.remove(i).count);
                    self.data.history.push(Visit { url, title, count: count + 1, time: store::now() });
                    if self.data.history.len() > MAX_HISTORY {
                        self.data.history.remove(0);
                    }
                    self.data.dirty = true;
                    if self.aside().is_some_and(|o| o.url == LIBRARY_URL) {
                        self.refresh_lists(HISTORY_URL);
                    }
                }
            }
            Event::IconReceived(_, u, b) if self.private => {
                let h = host(&u).to_string();
                if self.private_icons.get(&h) != Some(&b) {
                    self.icon_cache.remove(&h);
                    self.private_icons.insert(h, b);
                }
            }
            // The tab may be gone, and its window could have been a private one.
            Event::IconReceived(id, ..) if !self.has_tab(id) => {}
            Event::IconReceived(_, u, b) => {
                let path = icon_path(&u);
                if std::fs::read(&path).ok().as_ref() != Some(&b) && std::fs::write(path, b).is_ok() {
                    self.icon_cache.remove(host(&u));
                    self.data.changed.icons = true;
                }
            }
            Event::DefaultIconReceived(b) => {
                // Earlier versions saved this image as if it were the icon of the site.
                if !std::mem::replace(&mut self.data.default_icons_removed, true) && store::remove_icons(&b) {
                    self.icon_cache.clear();
                    self.data.changed.icons = true;
                }
            }
            Event::AudioChanged(id, b) => {
                if let Some(o) = self.tab_mut(id) {
                    o.audio = b;
                }
            }
            Event::MediaChanged(id, frame, uses) => {
                if let Some(o) = self.tab_mut(id) {
                    o.media.retain(|m| m.0 != frame);
                    if uses != 0 {
                        o.media.push((frame, uses));
                    }
                }
            }
            Event::PlayerChanged(id, player) => self.player_changed(id, player),
            Event::LoginFocused(id) => self.login_focused(id),
            Event::LoginSent(id, user, password) => self.login_sent(id, user, password),
            Event::SignedIn(id) => self.signed_in(id),
            Event::PasswordsMoved => {
                self.data.settings.passwords_moved = true;
                self.data.dirty = true;
            }
            Event::Verified(id, answer) if self.asking.as_ref().is_some_and(|a| a.id == id) => {
                self.space_verified(answer)
            }
            Event::Verified(_, answer) => self.verified(answer),
            Event::ExtensionsRead(_, v) => self.extensions_read(v),
            Event::ExtensionFailed(id) => self.extension_failed(id),
            Event::ExtensionReceived(_, r) => self.extension_received(r),
            Event::ExtensionPicked(path) => self.load_extension(self.active, path),
            Event::ExtensionLoaded(id, r) => self.extension_loaded(id, r),
            Event::IconsListed(id, page, answer) => self.icons_listed(id, &page, &answer),
            Event::SiteIcon(_, url, name, icon) => self.install_site(&url, &name, icon),
            Event::PanelWindow(id, window) => self.panel_window(id, window),
            Event::PanelMessage(id, m) => self.panel_message(id, &m),
            Event::PanelDismissed if !window::is_foreground(self.panel_hwnd) => self.close_panel(),
            Event::PanelDismissed => {}
            Event::PermissionRequested(id, r) => self.permission_requested(id, r),
            Event::PermissionsRead(id, v) => self.permissions_read(id, v),
            Event::CookiesCounted(id, n) => self.cookies_counted(id, n),
            Event::SiteCleared(id) => {
                if id == self.active {
                    self.run(Action::Reload);
                }
            }
            Event::BadCertificate(_, url) => drop(self.data.bad_certificates.insert(host(&url).into())),
            Event::InsecurePage(id, url) => self.insecure_page(id, url),
            Event::SiteUnreachable(id, why) => self.site_unreachable(id, why),
            Event::LoadAgain(id) => self.load(id),
            Event::PageMenu(id, m) => self.page_menu(id, m),
            Event::Found(id) => self.found(id),
            Event::ZoomChanged(id, v) => self.zoom_changed(id, v),
            Event::AreaChosen(id, area) => self.area_chosen(id, area),
            Event::Captured(id, v) => self.captured(id, v),
            Event::FileSaved(_, path) => self.file_saved(path),
            Event::ReaderChanged(_, s) => self.reader_changed(&s),
            Event::LanguageFound(id, language) => self.language_found(id, &language),
            Event::TextsToTranslate(id, v) => self.translate_texts(id, &v),
            Event::Translated(id, v) => self.translated(id, &v),
            Event::LanguageStep(id, from, to, step) => self.language_step(id, from, to, step),
            Event::PdfShown(id) => {
                if let Some(o) = self.tab_mut(id) {
                    o.is_pdf = true;
                }
            }
            Event::PdfRead(id, v) => self.open_pdf(id, v),
            Event::PdfAnswered(id, x) => self.pdf_answered(id, x),
            Event::Told(id, icon, text) => self.told(id, icon, text),
            Event::Blocked(id) => self.blocked(id),
            Event::TabTask(id, task) => self.tab_task(id, task),
            Event::LinkCleaned(id, url) => {
                if let Some(p) = self.index_of(id).and_then(|i| self.tabs[i].page()) {
                    p.navigate(&url);
                }
            }
            Event::ElementPicked(id, selector) => self.element_picked(id, selector),
            Event::InsecureAnswer(id, open) => self.insecure_answer(id, open),
            Event::NothingBefore(id) => self.nothing_before(id),
            Event::NotificationReceived(tab, m) => {
                let id = self.data.next_id;
                self.data.next_id += 1;
                let Some(o) = self.tab_mut(tab) else { return };
                o.notifies = true;
                if let Ok(n) = notifications::show(id, tab, m, self.private) {
                    self.notifications.push((tab, n));
                }
            }
            Event::NotificationClicked(id) => {
                if let Some((tab, n)) = self.take_notification(id) {
                    n.clicked();
                    window::bring_to_front(self.hwnd);
                    self.select(tab);
                }
            }
            Event::NotificationClosed(id) => {
                if let Some((_, n)) = self.take_notification(id) {
                    n.closed();
                }
            }
            Event::NotificationWithdrawn(id) => {
                if let Some((_, n)) = self.take_notification(id) {
                    n.withdraw();
                }
            }
            Event::HomePicture(id, ok) => self.home_picture_ready(id, ok),
            Event::PasswordsPicked(path) => self.import_passwords(&path),
            Event::InputStarted(id) => {
                if let Some(o) = self.tab_mut(id) {
                    o.has_input = true;
                }
            }
            Event::DownloadAsked(id, asked) => window::ask_download(self.hwnd, id, asked),
            Event::ExtensionWanted(id) => self.extension_wanted(id),
            Event::ThemesShown(id, on) => self.themes_shown(id, on),
            Event::ExtensionUnwanted(id, extension) => self.extension_unwanted(id, extension),
            Event::RemovalClosed => {
                if let Some((tab, _)) = self.removing.take() {
                    self.tell_tab(tab, "nav-extension-kept");
                }
            }
            Event::DownloadRefused(id) => self.close_if_empty(id),
            Event::DownloadStarted(id, o) => self.download_started(id, o),
            Event::DownloadChanged(id) => self.download_changed(id),
            Event::DownloadCheck(id) => self.check_download(id),
            Event::DownloadKept(id, ok) => self.download_kept(id, ok),
            Event::FolderPicked(path) => self.folder_picked(&path),
            Event::DataCleared(id) => self.send(id, "cleared", true.into()),
            Event::Suspended(id, ok) => {
                let shown = self.visible.contains(&id);
                if let Some(o) = self.tab_mut(id) {
                    if ok && !shown && o.page.is_some() {
                        o.state = TabState::Asleep;
                    }
                }
            }
            Event::PageFullScreen(id, b) => {
                if id == self.active {
                    self.page_fullscreen = b;
                    self.show_pages();
                    window::full_screen(self.hwnd, b || self.fullscreen);
                    self.layout();
                }
            }
            Event::PopupRequested(opener, g, d, background) => {
                let (Some(env), page_host) = (self.data.env.clone(), self.page_host) else { return };
                // The engine wants both pages in the same profile.
                let space = self.space_beside(opener);
                let profile = self.space_profile(space);
                let id = self.add_tab("", Some(opener));
                self.panel_opens(opener, id);
                if let Some(o) = self.tab_mut(id) {
                    (o.opener, o.space, o.profile) = (Some(opener), space, profile.clone());
                    o.popup = Some((g, d));
                    o.creating = engine::create_controller(&env, page_host, id, &profile).is_ok();
                }
                if !background {
                    self.select(id);
                }
            }
            Event::PageCrashed(id) if self.visible.contains(&id) && self.is_web_page(id) => {
                self.show_error(id, "crash")
            }
            Event::PageCrashed(id) => {
                if let Some(i) = self.index_of(id) {
                    self.keep_downloading(i);
                }
                if let Some(o) = self.tab_mut(id) {
                    o.unload();
                }
                if self.visible.contains(&id) {
                    self.layout();
                }
            }
            Event::Action(a) => self.run(a),
            Event::Imported(id, v) => self.imported(id, v),
            Event::PageMessage(id, m) => self.page_message(id, &m),
            Event::OpenUrl(s) => {
                if let Some(u) = parse_address(&s) {
                    self.close_bar();
                    if self.active_tab().is_some_and(Tab::is_home) { self.navigate(u) } else { self.open_tab(&u) }
                }
            }
            Event::OpenPage(url) => self.open_app_page(url),
            Event::WindowActive => self.check_default(),
            Event::BarInput => {
                if self.is_finding() {
                    self.find_again();
                } else if self.bar.open {
                    self.update_suggestions();
                }
            }
            // Activation can bounce while the bar is opening, only a real loss of focus closes it.
            Event::BarDismissed if !window::is_foreground(self.bar_hwnd) => self.leave_bar(),
            Event::BarKey(k) if self.bar.open => self.bar_key(k),
            Event::BarKey(_) | Event::BarDismissed => {}
            Event::BarMouse(x, y, clicked) => self.bar_mouse(x, y, clicked),
            Event::PopoverKey(k) => self.popover_key(k),
            Event::PopoverMouse(at, clicked) => self.popover_mouse(at, clicked),
            Event::PopoverWheel(at, d) => self.popover_wheel(at, d),
            Event::PopoverDismissed if !window::is_foreground(self.popover_hwnd) => self.close_popover(),
            Event::PopoverDismissed => {}
        }
        self.place_pages();
        self.refresh_library();
        self.invalidate();
    }

    fn controller_ready(&mut self, id: u64, c: Option<ICoreWebView2Controller>) {
        let (autofill, block_autoplay) = (self.data.settings.autofill, self.data.settings.block_autoplay);
        let (private, folder) = (self.private, self.data.settings.download_folder.clone());
        let (host, smartscreen) = (self.host_of(id), self.data.settings.smartscreen);
        let strict = self.data.settings.other_cookies != "allow";
        let zoom = self.data.settings.text_size as f64 / 100.0;
        let (Some(env), th, so) = (self.data.env.clone(), self.color_scheme(), self.dark()) else { return };
        let Some(o) = self.tab_mut(id).filter(|o| o.page.is_none()) else {
            if let Some(c) = c {
                unsafe {
                    let _ = c.Close();
                }
            }
            return;
        };
        o.creating = false;
        let popup = o.popup.take();
        let side = o.side.as_ref().map(|s| (s.extension.clone(), s.script.clone(), o.url.clone()));
        let is_side = side.is_some();
        let page = |c| match &side {
            Some((extension, script, url)) => Page::for_side(c, id, extension, script, url),
            None => Page::new(c, &env, id, o.is_app_page()),
        };
        let Some(p) = c.and_then(|c| page(c).ok()) else {
            if let Some((_, d)) = popup {
                unsafe {
                    let _ = d.Complete();
                }
            }
            return;
        };
        // The tab may have changed window while the engine was creating its page.
        p.set_parent(host);
        if o.is_app_page() {
            p.zoom(zoom);
        }
        p.theme(&th, so);
        p.smartscreen(smartscreen);
        p.stop_trackers(strict);
        // Nothing typed in a private page is kept.
        p.autofill(autofill && !private);
        p.block_autoplay(block_autoplay && !o.is_app_page());
        let known_folder = if private && !folder.is_empty() {
            p.set_download_folder(&folder);
            folder
        } else {
            p.download_folder()
        };
        p.visible(false);
        o.state = TabState::Awake;
        o.last_used = Instant::now();
        if let Some((g, d)) = &popup {
            let _ = p.adopt(g, d);
        }
        o.page = Some(p);
        let shared = o.profile == Profile::Shared;
        if shared {
            self.data.settings.download_folder = known_folder;
            self.first_page(id);
        }
        self.match_extensions(&[]);
        self.place_pages();
        if popup.is_none() && !is_side {
            self.load(id);
        }
        if id == self.active {
            self.select(id);
        } else if self.shown_tabs().contains(&id) {
            self.show_pages();
            self.layout();
            if self.glance().is_some_and(|o| o.id == id) {
                self.focus_glance();
            } else if id == self.aside {
                self.focus_aside();
            }
        }
    }
}
