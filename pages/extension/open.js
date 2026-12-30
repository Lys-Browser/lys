/* Loaded when the button of an extension is pressed: shows its window or side panel, or tells its worker. */
(async()=>{
  const [tab]=await chrome.tabs.query({active:true,currentWindow:true});
  const {openPanelOnActionClick}=await chrome.sidePanel?.getPanelBehavior()??{};
  if(openPanelOnActionClick)return chrome.sidePanel.open({tabId:tab?.id}).catch(()=>chrome.webview.postMessage('close'));
  const popup=await chrome.action.getPopup(tab?.id>=0?{tabId:tab.id}:{});
  if(popup)return location.replace(popup);
  const answer=await chrome.runtime.sendMessage({lysClicked:tab}).catch(()=>{});
  // The engine still runs the worker of an earlier version of Lys.
  if(answer!==undefined&&answer.bridge!==globalThis.lysBridge)return chrome.webview.postMessage('again');
  const {front,side}=answer??{};
  chrome.webview.postMessage(side?'side'+side:front?'show'+front:'close');
})();
