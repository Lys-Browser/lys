/* Added by Lys to the pages and to the worker of an extension. In the engine every tab is a window of its own,
   so the usual ways to find the current tab need an answer from Lys. */
(()=>{
  const {tabs,runtime,action,extension,sidePanel}=globalThis.chrome||{};
  if(!tabs||!runtime||globalThis.lysBridge)return;
  // Goes up with each change of this file: `open.js` finds out that the engine still runs an earlier one.
  globalThis.lysBridge=2;
  const find=tabs.query.bind(tabs),own=runtime.getURL('');
  // Set by Lys in the window of an extension: the tab that was on screen when it opened.
  const shown=globalThis.lysTab;
  // Set by Lys in a side panel.
  const isSide=globalThis.lysSide;
  // Extensions ask which of their pages is the window of their button, often to choose its width.
  if(shown&&!isSide&&extension?.getViews){
    const views=extension.getViews.bind(extension);
    extension.getViews=(filter={})=>{
      const others=views(filter).filter(v=>v!==self);
      return !filter.type||filter.type==='popup'?[self,...others]:others;
    };
  }
  const current=async()=>{
    if(shown){
      // The pages of Lys are not tabs of the engine. They look like an empty tab.
      if(!shown.window)return {id:-1,index:0,windowId:-1,active:true,highlighted:true,pinned:false,incognito:false,url:'chrome://newtab/',title:shown.title};
      const [tab]=await find({windowId:shown.window});
      // Pressing the button of an extension lets it know the address of the tab.
      return tab&&{...tab,url:tab.url||shown.url,title:tab.title||shown.title};
    }
    const open=(await find({active:true})).filter(t=>!t.url?.startsWith(own));
    return open.sort((a,b)=>b.lastAccessed-a.lastAccessed)[0];
  };
  const query=async(filter={})=>{
    const {currentWindow,lastFocusedWindow,highlighted,active,...rest}=filter;
    if(!currentWindow&&!lastFocusedWindow&&!(active&&!rest.windowId))return find(filter);
    const front=active||highlighted?await current():null,all=await find(rest);
    if(!active&&!highlighted)return all;
    return front&&(!Object.keys(rest).length||all.some(t=>t.id===front.id))?[front]:[];
  };
  tabs.query=(filter,done)=>{
    const found=query(filter||{});
    if(typeof done!=='function')return found;
    found.then(done,()=>done([]));
  };
  // The engine cannot bring a tab of Lys to the front, so Lys gets its address.
  const update=tabs.update.bind(tabs);
  let front='';
  tabs.update=(...given)=>{
    const changes=given.find(x=>x&&typeof x==='object');
    if(changes?.active&&typeof given[0]==='number')tabs.get(given[0]).then(({url})=>{
      front=url||'';
      if((shown||isSide)&&front)chrome.webview.postMessage('show'+front);
    },()=>{});
    return update(...given);
  };
  // The engine has no side panel: Lys shows its page. `1` comes before a page that only goes with this tab.
  let side='',blank=false;
  if(sidePanel?.open){
    // For the engine, the number that the pages of Lys have here stands for every tab.
    const setOptions=sidePanel.setOptions.bind(sidePanel);
    sidePanel.setOptions=async(options,...more)=>{options?.tabId<0?blank=true:await setOptions(options,...more)};
    sidePanel.open=async target=>{
      if(isSide)return;
      const tabId=target?.tabId??(await current())?.id,all=await sidePanel.getOptions({});
      const {path,enabled}=tabId>=0?await sidePanel.getOptions({tabId}):all;
      // The extension wants a panel for the page of a tab, and this one is a page of Lys.
      if(tabId<0&&blank)side='none';
      else if(!path||enabled===false)throw new Error('No active side panel');
      else side=(path===all.path?'0':'1')+new URL(path,runtime.getURL('')).href;
      if(globalThis.document)chrome.webview?.postMessage('side'+side);
    };
  }
  // Sent by `lys-open.html` when the extension has no window to show.
  if(!globalThis.document)runtime.onMessage.addListener((message,sender,answer)=>{
    if(!message?.lysClicked||sender.url!==own+'lys-open.html')return;
    front=side='';
    action?.onClicked.dispatch(message.lysClicked);
    const end=Date.now()+600,wait=()=>side||Date.now()>end?answer({front,side,bridge:globalThis.lysBridge}):setTimeout(wait,30);
    wait();
    return true;
  });
})();
