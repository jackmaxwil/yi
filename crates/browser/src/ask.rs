//! Design mode's question to a page: one fixed script, asked with data. What element is at a
//! point, change one of its styles, put them all back; and whether a text field has the keyboard.

use serde_json::{Map, Value, json};
use yi_types::acp_page::{ELEMENT_HTML, ELEMENT_WORDS};

/// How long the page may take over one question, in milliseconds.
const PATIENCE: u32 = 500;
/// Elements the page keeps as changed; the script refuses a pick past it.
pub const MAX_ELEMENTS: u32 = 64;

/// Invariant: a property nobody set only follows the page, so a reset never lists it as a change.
/// A field is scrolled into view once for each new height, which a phone's keyboard changes.
const SCRIPT: &str = r#"function(a){
var S=window.__ydDesign||(window.__ydDesign={list:[],cur:-1});
if(a.op==='field'){var f=document.activeElement;
 while(f&&f.shadowRoot&&f.shadowRoot.activeElement)f=f.shadowRoot.activeElement;
 var on=!!f&&!f.readOnly&&!f.disabled&&(f.isContentEditable||f.tagName==='TEXTAREA'||
  f.tagName==='INPUT'&&!/^(button|checkbox|color|file|hidden|image|radio|range|reset|submit)$/.test(f.type));
 if(on&&S.tall!==innerHeight){S.tall=innerHeight;f.scrollIntoView({block:'nearest'})}
 return {field:on}}
var px=function(v){return parseFloat(v)||0};
if(a.op==='at'){
 var hit=document.elementFromPoint(a.x,a.y);if(!hit)return null;
 var i=-1;for(var k=0;k<S.list.length;k++){if(S.list[k].el===hit)i=k}
 if(i<0){if(S.list.length>=a.max)return {full:true};
  S.list.push({el:hit,style:hit.getAttribute('style'),text:hit.textContent,set:{},was:{}});i=S.list.length-1}
 S.cur=i}
if(a.op==='reset'){S.list.forEach(function(e){
 if(e.style===null)e.el.removeAttribute('style');else e.el.setAttribute('style',e.style);
 if(e.el.children.length===0&&e.el.textContent!==e.text)e.el.textContent=e.text;e.set={}})}
var e=S.list[S.cur];if(!e||!e.el.isConnected)return null;
var el=e.el,st=el.style;
if(a.op==='set'){e.set[a.p]=true;
 if(a.p==='size'){st.setProperty('box-sizing','border-box');
  if(getComputedStyle(el).display==='inline')st.setProperty('display','inline-block');
  st.setProperty('width',a.a+'px');st.setProperty('height',a.b+'px')}
 if(a.p==='padding')st.setProperty('padding',a.a+'px '+a.b+'px');
 if(a.p==='fill')st.setProperty('background-color',a.v);
 if(a.p==='text')st.setProperty('color',a.v);
 if(a.p==='corners')st.setProperty('border-radius',a.a+'px');
 if(a.p==='says'&&el.children.length===0)el.textContent=a.v}
var cs=getComputedStyle(el),r=el.getBoundingClientRect();
var next=el.nextElementSibling,par=el.parentElement;
var cls=typeof el.className==='string'?el.className.trim().split(/\s+/)[0]:'';
var name=el.tagName.toLowerCase()+(el.id?'#'+el.id:(cls?'.'+cls:''));
var src='',fk=Object.keys(el).find(function(k){return k.indexOf('__reactFiber$')===0});
var f=fk?el[fk]:null;
for(var n=0;f&&n<50&&!src;n++){var d=f._debugSource;
 if(d&&d.fileName)src=d.fileName+':'+d.lineNumber;f=f.return}
var now={w:r.width,h:r.height,pv:px(cs.paddingTop),ph:px(cs.paddingLeft),
 fill:cs.backgroundColor,ink:cs.color,radius:px(cs.borderTopLeftRadius),
 says:String(el.textContent||'').slice(0,a.words)};
var own={size:['w','h'],padding:['pv','ph'],fill:['fill'],text:['ink'],
 corners:['radius'],says:['says']};
for(var p in own)if(!e.set[p])own[p].forEach(function(q){e.was[q]=now[q]});
return {n:S.cur,name:name.slice(0,128),source:String(src).slice(0,512),
 leaf:el.children.length===0,x:r.left,y:r.top,
 html:el.outerHTML.slice(0,a.html),html_size:el.outerHTML.length,
 gap:next?next.getBoundingClientRect().top-r.bottom:0,
 inset:par?r.left-par.getBoundingClientRect().left:0,now:now,was:e.was}
}"#;

impl crate::Router {
    /// Asks the page `args` and returns the id its [`crate::Update::Answer`] comes back under.
    /// The caps are set here, so whoever sent `args` cannot raise them.
    pub fn ask(&mut self, args: &Map<String, Value>) -> u64 {
        let mut args = args.clone();
        args.insert("max".to_owned(), json!(MAX_ELEMENTS));
        args.insert("words".to_owned(), json!(ELEMENT_WORDS));
        args.insert("html".to_owned(), json!(ELEMENT_HTML));
        let expression = format!("({SCRIPT})({})", Value::Object(args));
        self.raw(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "timeout": PATIENCE}),
        )
    }
}
