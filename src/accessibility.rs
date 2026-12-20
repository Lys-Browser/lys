//! UI Automation: describes the native interface to Narrator and other screen readers.
#![allow(non_upper_case_globals)]
use crate::{
    app::{App, GROUPS, Node, Role, Zone},
    i18n::t,
    window,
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
    core::{BOOL, BSTR, IUnknown, IUnknownImpl, Interface, Result, implement},
};

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Root,
    /// Position in `GROUPS`.
    Group(usize),
    Item(Zone),
}

/// An element of one window. It holds no data: everything is read again from the window when asked.
#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IRawElementProviderFragmentRoot,
    IInvokeProvider,
    ISelectionItemProvider,
    IExpandCollapseProvider,
    IToggleProvider
)]
struct Element {
    window: HWND,
    place: Place,
}

fn gone<T>() -> Result<T> {
    Err(windows::core::Error::from_hresult(windows::core::HRESULT(UIA_E_ELEMENTNOTAVAILABLE as i32)))
}
/// Tells UI Automation that there is nothing, which is not a failure.
fn nothing<T>() -> Result<T> {
    Err(windows::core::Error::empty())
}
impl Element {
    fn at<T: Interface>(&self, place: Place) -> Result<T> {
        let x: IUnknown = Element { window: self.window, place }.into();
        x.cast()
    }
    fn read<T>(&self, f: impl FnOnce(&mut App) -> T) -> Result<T> {
        window::with_app(self.window, f).map_or_else(gone, Ok)
    }
    fn nodes(&self) -> Result<Vec<Node>> {
        let h = self.window;
        self.read(|a| a.nodes(h))
    }
    fn node(&self) -> Result<Node> {
        let Place::Item(z) = self.place else { return nothing() };
        self.nodes()?.into_iter().find(|n| n.zone == z).map_or_else(gone, Ok)
    }
    fn is_main(&self) -> Result<bool> {
        let h = self.window;
        self.read(|a| a.hwnd == h)
    }
    /// Elements right under this one.
    fn children(&self) -> Result<Vec<Place>> {
        let (nodes, grouped) = (self.nodes()?, self.is_main()?);
        Ok(match self.place {
            Place::Root if grouped => {
                (0..GROUPS.len()).filter(|g| nodes.iter().any(|n| n.group == *g)).map(Place::Group).collect()
            }
            Place::Root => nodes.into_iter().map(|n| Place::Item(n.zone)).collect(),
            Place::Group(g) => nodes.into_iter().filter(|n| n.group == g).map(|n| Place::Item(n.zone)).collect(),
            Place::Item(_) => vec![],
        })
    }
    fn parent(&self) -> Result<Place> {
        match self.place {
            Place::Root => nothing(),
            Place::Item(_) if self.is_main()? => Ok(Place::Group(self.node()?.group)),
            _ => Ok(Place::Root),
        }
    }
    fn press(&self) -> Result<()> {
        let (h, Place::Item(z)) = (self.window, self.place) else { return nothing() };
        window::press(h, z);
        Ok(())
    }
}

impl IRawElementProviderSimple_Impl for Element_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }
    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        let role = self.node()?.role;
        let has = match role {
            Role::Button | Role::Edit | Role::MenuItem | Role::ListItem => pattern == UIA_InvokePatternId,
            Role::Tab => pattern == UIA_SelectionItemPatternId || pattern == UIA_InvokePatternId,
            Role::Switch(_) => pattern == UIA_TogglePatternId,
            Role::Folder(_) => pattern == UIA_ExpandCollapsePatternId,
            Role::Text | Role::Splitter => false,
        };
        if has { Ok(self.to_interface()) } else { nothing() }
    }
    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        let kind = |id: UIA_CONTROLTYPE_ID| Ok(VARIANT::from(id.0));
        if self.place == Place::Root {
            let (main, h) = (self.is_main()?, self.window);
            return match property {
                // The main window keeps its own title and type.
                UIA_ControlTypePropertyId if !main => {
                    let menu = self.read(|a| a.popover_hwnd == h)?;
                    kind(if menu { UIA_MenuControlTypeId } else { UIA_PaneControlTypeId })
                }
                UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => Ok(true.into()),
                _ => Ok(VARIANT::default()),
            };
        }
        if let Place::Group(g) = self.place {
            return match property {
                UIA_NamePropertyId => Ok(VARIANT::from(t(GROUPS[g]).as_str())),
                UIA_ControlTypePropertyId => kind(if g == 0 { UIA_TabControlTypeId } else { UIA_ToolBarControlTypeId }),
                UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => Ok(true.into()),
                _ => Ok(VARIANT::default()),
            };
        }
        let n = self.node()?;
        match property {
            UIA_NamePropertyId => Ok(VARIANT::from(n.name.as_str())),
            UIA_ControlTypePropertyId => kind(match n.role {
                Role::Button | Role::Switch(_) => UIA_ButtonControlTypeId,
                Role::Tab => UIA_TabItemControlTypeId,
                Role::Edit => UIA_EditControlTypeId,
                Role::Text => UIA_TextControlTypeId,
                Role::MenuItem => UIA_MenuItemControlTypeId,
                Role::ListItem => UIA_ListItemControlTypeId,
                Role::Folder(_) => UIA_TreeItemControlTypeId,
                Role::Splitter => UIA_ThumbControlTypeId,
            }),
            UIA_IsKeyboardFocusablePropertyId => Ok((n.role != Role::Text).into()),
            UIA_HasKeyboardFocusPropertyId => Ok(n.focused.into()),
            UIA_IsEnabledPropertyId | UIA_IsControlElementPropertyId | UIA_IsContentElementPropertyId => {
                Ok(true.into())
            }
            // Rows that the list has scrolled away have no place.
            UIA_IsOffscreenPropertyId => Ok((n.area.right <= n.area.left).into()),
            _ => Ok(VARIANT::default()),
        }
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        if self.place == Place::Root { unsafe { UiaHostProviderFromHwnd(self.window) } } else { nothing() }
    }
}

impl IRawElementProviderFragment_Impl for Element_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        let place = match direction {
            NavigateDirection_Parent => Some(self.parent()?),
            NavigateDirection_FirstChild => self.children()?.first().copied(),
            NavigateDirection_LastChild => self.children()?.last().copied(),
            _ => {
                let parent = Element { window: self.window, place: self.parent()? };
                let v = parent.children()?;
                let i = v.iter().position(|p| *p == self.place).map_or_else(gone, Ok)?;
                let next = if direction == NavigateDirection_NextSibling { Some(i + 1) } else { i.checked_sub(1) };
                next.and_then(|i| v.get(i)).copied()
            }
        };
        place.map_or_else(nothing, |p| self.at(p))
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        let id = match self.place {
            // Windows already gives one to the root.
            Place::Root => return Ok(std::ptr::null_mut()),
            Place::Group(g) => [1, g as i32, 0],
            Place::Item(z) => {
                let (kind, n) = z.key();
                [2, kind, n as i32]
            }
        };
        unsafe {
            let v = SafeArrayCreateVector(VT_I4, 0, 4);
            for (i, x) in [UiaAppendRuntimeId as i32].into_iter().chain(id).enumerate() {
                SafeArrayPutElement(v, &(i as i32), &x as *const i32 as *const _)?;
            }
            Ok(v)
        }
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let h = self.window;
        let nodes = self.nodes()?;
        let areas = nodes.iter().filter(|n| match self.place {
            Place::Root => false,
            Place::Group(g) => n.group == g && n.area.right > n.area.left,
            Place::Item(z) => n.zone == z && n.area.right > n.area.left,
        });
        let all = areas.map(|n| n.area).reduce(|mut a, b| {
            (a.left, a.top) = (a.left.min(b.left), a.top.min(b.top));
            (a.right, a.bottom) = (a.right.max(b.right), a.bottom.max(b.bottom));
            a
        });
        let Some(a) = all else { return Ok(UiaRect::default()) };
        let k = self.read(|x| x.dpi)? / 96.0;
        // Mirrored, the end of the element is on its left.
        let edge = if crate::i18n::is_rtl() { a.right } else { a.left };
        let mut p = POINT { x: crate::window::turned(h, (edge * k) as i32), y: (a.top * k) as i32 };
        unsafe {
            let _ = ClientToScreen(h, &mut p);
        }
        let size = |v: f32| (v * k) as f64;
        Ok(UiaRect { left: p.x as f64, top: p.y as f64, width: size(a.right - a.left), height: size(a.bottom - a.top) })
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        let (true, Place::Item(z)) = (self.is_main()?, self.place) else { return Ok(()) };
        self.read(|a| a.focus_zone(z))
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        self.at(Place::Root)
    }
}

impl IRawElementProviderFragmentRoot_Impl for Element_Impl {
    fn ElementProviderFromPoint(&self, x: f64, y: f64) -> Result<IRawElementProviderFragment> {
        let mut p = POINT { x: x as i32, y: y as i32 };
        unsafe {
            let _ = ScreenToClient(self.window, &mut p);
        }
        let k = self.read(|a| a.dpi)? / 96.0;
        let (x, y) = (crate::window::turned(self.window, p.x) as f32 / k, p.y as f32 / k);
        let under = self.nodes()?.into_iter().rev().find(|n| crate::draw::contains(&n.area, x, y));
        self.at(under.map_or(Place::Root, |n| Place::Item(n.zone)))
    }
    fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
        let focused = self.nodes()?.into_iter().find(|n| n.focused);
        focused.map_or_else(nothing, |n| self.at(Place::Item(n.zone)))
    }
}

impl IInvokeProvider_Impl for Element_Impl {
    fn Invoke(&self) -> Result<()> {
        self.press()
    }
}
impl ISelectionItemProvider_Impl for Element_Impl {
    fn Select(&self) -> Result<()> {
        self.press()
    }
    fn AddToSelection(&self) -> Result<()> {
        self.press()
    }
    fn RemoveFromSelection(&self) -> Result<()> {
        Ok(())
    }
    fn IsSelected(&self) -> Result<BOOL> {
        let Place::Item(z) = self.place else { return Ok(false.into()) };
        Ok(self.read(|a| a.is_selected(z))?.into())
    }
    fn SelectionContainer(&self) -> Result<IRawElementProviderSimple> {
        self.at(self.parent()?)
    }
}
impl IExpandCollapseProvider_Impl for Element_Impl {
    fn Expand(&self) -> Result<()> {
        if self.node()?.role == Role::Folder(false) { self.press() } else { Ok(()) }
    }
    fn Collapse(&self) -> Result<()> {
        if self.node()?.role == Role::Folder(true) { self.press() } else { Ok(()) }
    }
    fn ExpandCollapseState(&self) -> Result<ExpandCollapseState> {
        let open = self.node()?.role == Role::Folder(true);
        Ok(if open { ExpandCollapseState_Expanded } else { ExpandCollapseState_Collapsed })
    }
}
impl IToggleProvider_Impl for Element_Impl {
    fn Toggle(&self) -> Result<()> {
        self.press()
    }
    fn ToggleState(&self) -> Result<ToggleState> {
        Ok(if self.node()?.role == Role::Switch(true) { ToggleState_On } else { ToggleState_Off })
    }
}

/// Answers `WM_GETOBJECT`, when the question is for UI Automation.
pub fn answer(h: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if lp.0 as i32 != UiaRootObjectId {
        return None;
    }
    let root: IRawElementProviderSimple = Element { window: h, place: Place::Root }.into();
    Some(unsafe { UiaReturnRawElementProvider(h, wp, lp, &root) })
}
/// Says where the keyboard is now. No `App` may be borrowed, because the answer asks the window again.
pub fn announce(h: HWND) {
    if unsafe { !UiaClientsAreListening().as_bool() } {
        return;
    }
    let Some((node, bar, recent)) = window::with_app(h, |a| {
        (a.nodes(h).into_iter().find(|n| n.focused), h == a.bar_hwnd, h == a.popover_hwnd && a.is_choosing_recent())
    }) else {
        return;
    };
    let Some(node) = node else { return };
    unsafe {
        // The keyboard stays in the text field or in the page, so the entry is only read aloud.
        if bar || recent {
            let root: IRawElementProviderSimple = Element { window: h, place: Place::Root }.into();
            let _ = UiaRaiseNotificationEvent(
                &root,
                NotificationKind_Other,
                NotificationProcessing_ImportantMostRecent,
                &BSTR::from(node.name),
                &BSTR::from("lys-entry"),
            );
        } else {
            let item: IRawElementProviderSimple = Element { window: h, place: Place::Item(node.zone) }.into();
            let _ = UiaRaiseAutomationEvent(&item, UIA_AutomationFocusChangedEventId);
        }
    }
}
