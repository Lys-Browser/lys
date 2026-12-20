//! UI Automation: describes the screens to Narrator and other screen readers.
#![allow(non_upper_case_globals)]
use crate::{
    app::{Node, Role, Zone},
    draw::contains,
    i18n::is_rtl,
    window::{self, pixels, to_layout},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{ClientToScreen, ScreenToClient},
        System::{
            Com::SAFEARRAY,
            Ole::{SafeArrayCreateVector, SafeArrayPutElement},
            Variant::{VARIANT, VT_I4},
        },
        UI::Accessibility::*,
    },
    core::{BSTR, IUnknown, IUnknownImpl, Interface, Result, implement},
};

/// The window, or the item at this position of the current screen.
#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot,
    IInvokeProvider,
    IToggleProvider
)]
struct Element {
    window: HWND,
    item: Option<usize>,
}

fn gone<T>() -> Result<T> {
    Err(windows::core::Error::from_hresult(windows::core::HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32)))
}
/// Tells UI Automation that there is nothing, which is not a failure.
fn nothing<T>() -> Result<T> {
    Err(windows::core::Error::empty())
}
fn nodes() -> Result<Vec<Node>> {
    window::with(|a| a.nodes()).map_or_else(gone, Ok)
}
impl Element {
    fn at<T: Interface>(&self, item: Option<usize>) -> Result<T> {
        let x: IUnknown = Element { window: self.window, item }.into();
        x.cast()
    }
    fn node(&self) -> Result<Node> {
        let Some(i) = self.item else { return nothing() };
        nodes()?.into_iter().nth(i).map_or_else(gone, Ok)
    }
    fn press(&self) -> Result<()> {
        window::press(self.node()?.zone);
        Ok(())
    }
}

impl IRawElementProviderSimple_Impl for Element_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }
    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        let has = match self.node()?.role {
            Role::Button | Role::Link => pattern == UIA_InvokePatternId,
            Role::Radio(_) | Role::Check(_) => pattern == UIA_TogglePatternId,
            Role::Text | Role::Progress => false,
        };
        if has { Ok(self.to_interface()) } else { nothing() }
    }
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        if self.item.is_none() {
            // The window keeps its own title and type.
            return Ok(VARIANT::default());
        }
        let n = self.node()?;
        Ok(match property {
            UIA_NamePropertyId => VARIANT::from(n.name.as_str()),
            UIA_ControlTypePropertyId => VARIANT::from(
                match n.role {
                    Role::Text => UIA_TextControlTypeId,
                    Role::Button => UIA_ButtonControlTypeId,
                    Role::Link => UIA_HyperlinkControlTypeId,
                    Role::Radio(_) => UIA_RadioButtonControlTypeId,
                    Role::Check(_) => UIA_CheckBoxControlTypeId,
                    Role::Progress => UIA_ProgressBarControlTypeId,
                }
                .0,
            ),
            UIA_IsKeyboardFocusablePropertyId => (n.zone != Zone::None).into(),
            UIA_HasKeyboardFocusPropertyId => n.focused.into(),
            UIA_IsEnabledPropertyId | UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => true.into(),
            _ => VARIANT::default(),
        })
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.item.is_none() { unsafe { UiaHostProviderFromHwnd(self.window) } } else { nothing() }
    }
}

impl IRawElementProviderFragment_Impl for Element_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let count = nodes()?.len();
        let item = match (self.item, direction) {
            (Some(_), NavigateDirection_Parent) => return self.at(None),
            (None, NavigateDirection_FirstChild) => Some(0),
            (None, NavigateDirection_LastChild) => count.checked_sub(1),
            (Some(i), NavigateDirection_NextSibling) => Some(i + 1),
            (Some(i), NavigateDirection_PreviousSibling) => i.checked_sub(1),
            _ => None,
        };
        item.filter(|i| *i < count).map_or_else(nothing, |i| self.at(Some(i)))
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        // Windows already gives one to the window.
        let Some(i) = self.item else { return Ok(std::ptr::null_mut()) };
        unsafe {
            let v = SafeArrayCreateVector(VT_I4, 0, 2);
            for (at, x) in [UiaAppendRuntimeId as i32, i as i32].into_iter().enumerate() {
                SafeArrayPutElement(v, &(at as i32), &x as *const i32 as *const _)?;
            }
            Ok(v)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        if self.item.is_none() {
            return Ok(UiaRect::default());
        }
        let (a, h) = (self.node()?.area, self.window);
        // Mirrored, the end of the item is on its left.
        let left = if is_rtl() { crate::app::WIDTH - a.right } else { a.left };
        let mut p = POINT { x: pixels(h, left), y: pixels(h, a.top) };
        let _ = unsafe { ClientToScreen(h, &mut p) };
        let (width, height) = (pixels(h, a.right - a.left) as f64, pixels(h, a.bottom - a.top) as f64);
        Ok(UiaRect { left: p.x as f64, top: p.y as f64, width, height })
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        let Ok(n) = self.node() else { return Ok(()) };
        window::with(|a| a.focus = n.zone).map_or_else(gone, Ok)
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        self.at(None)
    }
}
impl IRawElementProviderFragmentRoot_Impl for Element_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let mut p = POINT { x: x as i32, y: y as i32 };
        let _ = unsafe { ScreenToClient(self.window, &mut p) };
        let (x, y) = to_layout(self.window, p.x, p.y);
        self.at(nodes()?.iter().rposition(|n| contains(&n.area, x, y)))
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        nodes()?.iter().position(|n| n.focused).map_or_else(nothing, |i| self.at(Some(i)))
    }
}
impl IInvokeProvider_Impl for Element_Impl {
    fn Invoke(&self) -> Result<()> {
        self.press()
    }
}
impl IToggleProvider_Impl for Element_Impl {
    fn Toggle(&self) -> Result<()> {
        self.press()
    }
    fn ToggleState(&self) -> Result<ToggleState> {
        let on = matches!(self.node()?.role, Role::Radio(true) | Role::Check(true));
        Ok(if on { ToggleState_On } else { ToggleState_Off })
    }
}

/// Answers `WM_GETOBJECT`, when the question is for UI Automation.
pub fn answer(h: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if lp.0 as i32 != UiaRootObjectId {
        return None;
    }
    let root: IRawElementProviderSimple = Element { window: h, item: None }.into();
    Some(unsafe { UiaReturnRawElementProvider(h, wp, lp, &root) })
}
/// Reads the title of the screen, then says where the keyboard is.
pub fn announce(h: HWND) {
    if unsafe { !UiaClientsAreListening().as_bool() } {
        return;
    }
    let Ok(nodes) = nodes() else { return };
    let texts: Vec<_> = nodes.iter().filter(|n| n.role == Role::Text).map(|n| n.name.as_str()).collect();
    unsafe {
        let root: IRawElementProviderSimple = Element { window: h, item: None }.into();
        let (text, id) = (BSTR::from(texts.join(". ")), BSTR::from("lys-setup"));
        // Moving through the buttons does not read the same screen again.
        thread_local!(static SAID: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
        if SAID.replace(text.to_string()) != text.to_string() {
            let most = NotificationProcessing_ImportantMostRecent;
            let _ = UiaRaiseNotificationEvent(&root, NotificationKind_Other, most, &text, &id);
        }
        if let Some(i) = nodes.iter().position(|n| n.focused) {
            let item: IRawElementProviderSimple = Element { window: h, item: Some(i) }.into();
            let _ = UiaRaiseAutomationEvent(&item, UIA_AutomationFocusChangedEventId);
        }
    }
}
