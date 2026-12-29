use std::{cell::Cell, cell::RefCell, collections::HashMap, rc::Rc};

use base64::{Engine, engine::general_purpose::STANDARD};
use block2::RcBlock;
use nsh_core::web_resource::{WebResource, WebUrlScheme};
use nsh_platform_apple::web_scheme::{SchemeServer, serve};
use nsh_platform_macos::{
    ComponentContext, Components, NativeComponent,
    objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, rc::Retained},
    objc2_app_kit::{NSAutoresizingMaskOptions, NSView},
    objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSString},
};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKContentWorld, WKFrameInfo, WKNavigationAction,
    WKNavigationActionPolicy, WKNavigationDelegate, WKScriptMessage, WKScriptMessageHandler,
    WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore,
};
use serde::Deserialize;
use serde_json::{Value, json};

const DOCUMENT_URL: &str = "devcroft-artifact://document/index.html";
const ASSET_ROOT: &str = "devcroft-artifact://assets/";
// Bump the identifier whenever the policy changes. WebKit persists lists by ID.
const RULE_ID: &str = "devcroft-artifact-network-v1";
const RULES: &str = r#"[
  {"trigger":{"url-filter":".*"},"action":{"type":"block"}},
  {"trigger":{"url-filter":"^about:blank$"},"action":{"type":"ignore-previous-rules"}},
  {"trigger":{"url-filter":"^devcroft-artifact://"},"action":{"type":"ignore-previous-rules"}},
  {"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}}
]"#;
const SHELL: &str = r#"<!doctype html><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; frame-src devcroft-artifact://document; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<style>html,body,iframe{width:100%;height:100%;border:0;margin:0;display:block}body{background:#fff}</style>
<iframe id="artifact-frame" title="Artifact preview" sandbox="allow-scripts" src="devcroft-artifact://document/index.html"></iframe>"#;
const DOCUMENT_POLICY: &str = r#"<meta charset="utf-8">
<meta http-equiv="x-dns-prefetch-control" content="off">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline' devcroft-artifact://assets; style-src 'unsafe-inline' devcroft-artifact://assets; img-src data: devcroft-artifact://assets; font-src devcroft-artifact://assets; media-src devcroft-artifact://assets; base-uri devcroft-artifact://assets; form-action 'none'; frame-src 'none'; worker-src 'none'">
<base href="devcroft-artifact://assets/">"#;
use devcroft_protocol::artifact_limits::{MAX_ASSETS, MAX_FILE_BYTES, MAX_TOTAL_ASSET_BYTES};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Document {
    token: String,
    content: String,
    initial_mode: ReviewMode,
    assets: Vec<Asset>,
    reveal: Option<Locator>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Asset {
    path: String,
    mime_type: String,
    content_base64: String,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Locator {
    path: Vec<u16>,
    quote: String,
}

impl Locator {
    fn valid(&self) -> bool {
        self.path.len() <= 24 && !self.quote.trim().is_empty() && self.quote.len() <= 1024
    }
}

#[derive(Deserialize, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Message {
    Ready {
        token: String,
    },
    Reveal {
        token: String,
        found: bool,
    },
    Selection {
        token: String,
        selection: Option<Locator>,
    },
}

impl Message {
    fn valid(&self, expected: &str) -> bool {
        match self {
            Self::Ready { token } | Self::Reveal { token, .. } => token == expected,
            Self::Selection { token, selection } => {
                token == expected && selection.as_ref().is_none_or(Locator::valid)
            }
        }
    }
}

fn is_document_frame(main_frame: bool, url: Option<&str>) -> bool {
    !main_frame && url == Some(DOCUMENT_URL)
}

struct HandlerState {
    preview: std::rc::Weak<Preview>,
    view_token: String,
    bridge_token: String,
    shell_started: Cell<bool>,
    document_started: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = HandlerState]
    struct ArtifactWebHandler;

    unsafe impl NSObjectProtocol for ArtifactWebHandler {}

    #[allow(non_snake_case)]
    unsafe impl WKNavigationDelegate for ArtifactWebHandler {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        unsafe fn webView_decidePolicyForNavigationAction_decisionHandler(
            &self,
            _web: &WKWebView,
            action: &WKNavigationAction,
            decide: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let allowed = unsafe {
                let url = action.request().URL().and_then(|url| url.absoluteString());
                action.targetFrame().zip(url).is_some_and(|(frame, url)| {
                    if frame.isMainFrame() && url.to_string() == "about:blank" {
                        !self.ivars().shell_started.replace(true)
                    } else {
                        !frame.isMainFrame()
                            && action
                                .sourceFrame()
                                .is_some_and(|source| source.isMainFrame())
                            && url.to_string() == DOCUMENT_URL
                            && !self.ivars().document_started.replace(true)
                    }
                })
            };
            decide.call((if allowed {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }
    }

    #[allow(non_snake_case)]
    unsafe impl WKScriptMessageHandler for ArtifactWebHandler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        unsafe fn userContentController_didReceiveScriptMessage(
            &self,
            _controller: &WKUserContentController,
            message: &WKScriptMessage,
        ) {
            let Some(preview) = self.ivars().preview.upgrade() else {
                return;
            };
            let frame = unsafe { message.frameInfo() };
            let url = unsafe { frame.request().URL().and_then(|url| url.absoluteString()) };
            let url = url.map(|url| url.to_string());
            if !is_document_frame(unsafe { frame.isMainFrame() }, url.as_deref()) {
                return;
            }
            let Ok(body) = unsafe { message.body() }.downcast::<NSString>() else {
                return;
            };
            if body.length() > 8192 {
                return;
            }
            let Ok(msg) = serde_json::from_str::<Message>(&body.to_string()) else {
                return;
            };
            if !msg.valid(&self.ivars().bridge_token) {
                return;
            }
            {
                let mut current = preview.current.borrow_mut();
                let Some(active) = current.as_mut().filter(|a| std::ptr::eq(&*a.handler, self))
                else {
                    return;
                };
                if matches!(msg, Message::Ready { .. }) {
                    active.frame = Some(frame);
                    // Props can change while the rule list or document loads.
                    active.evaluate(format!(
                        "window.__devcroftMode({}); window.__devcroftReveal({});",
                        json!(preview.props.borrow().mode(active.initial_mode)),
                        json!(preview.props.borrow().reveal(&active.initial_reveal))
                    ));
                }
            }
            let mut event = json!(msg);
            event["token"] = json!(self.ivars().view_token);
            preview.context.emit("message", event);
        }
    }
);

// Props can arrive before the document, during rule lookup, or after Ready.
// An explicit null reveal overrides the document's initial locator.
#[derive(Default)]
struct PreviewProps {
    pending_mode: Option<ReviewMode>,
    pending_reveal: Option<Option<Locator>>,
}

impl PreviewProps {
    fn mode(&self, initial: ReviewMode) -> ReviewMode {
        self.pending_mode.unwrap_or(initial)
    }

    fn reveal<'a>(&'a self, initial: &'a Option<Locator>) -> &'a Option<Locator> {
        self.pending_reveal.as_ref().unwrap_or(initial)
    }
}

struct ActivePreview {
    initial_mode: ReviewMode,
    initial_reveal: Option<Locator>,
    web: Retained<WKWebView>,
    handler: Retained<ArtifactWebHandler>,
    world: Retained<WKContentWorld>,
    frame: Option<Retained<WKFrameInfo>>,
    _scheme: SchemeServer,
}

struct Preview {
    container: Retained<NSView>,
    current: RefCell<Option<ActivePreview>>,
    props: RefCell<PreviewProps>,
    pending: RefCell<Option<(Document, WebUrlScheme)>>,
    context: ComponentContext,
    mtm: MainThreadMarker,
}

impl ActivePreview {
    fn evaluate(&self, script: String) {
        // None targets the shell. Only address the frame that sent Ready.
        let Some(frame) = self.frame.as_deref() else {
            return;
        };
        unsafe {
            self.web
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(&script),
                    Some(frame),
                    &self.world,
                    None,
                );
        }
    }
}

impl Drop for ActivePreview {
    fn drop(&mut self) {
        // ActivePreview owns registration for exactly one document, including on unmount.
        unsafe {
            self.web
                .configuration()
                .userContentController()
                .removeScriptMessageHandlerForName_contentWorld(
                    &NSString::from_str("artifact"),
                    &self.world,
                );
            self.web.setNavigationDelegate(None);
            self.web.stopLoading();
        }
        self.web.removeFromSuperview();
    }
}

impl Preview {
    fn evaluate(&self, script: String) {
        if let Some(active) = self.current.borrow().as_ref() {
            active.evaluate(script);
        }
    }

    fn install(
        self: &Rc<Self>,
        document: Document,
        scheme: WebUrlScheme,
        rules: &WKContentRuleList,
    ) {
        let mtm = self.mtm;
        // These configuration APIs are called on the main thread before creating the view.
        unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
            let Some(scheme) = serve(mtm, config.as_ref(), &[scheme]) else {
                self.error(&document.token);
                return;
            };
            let controller = config.userContentController();
            controller.addContentRuleList(rules);
            let world = WKContentWorld::worldWithName(&NSString::from_str("DevcroftArtifact"), mtm);
            let bridge_token = uuid::Uuid::new_v4().to_string();
            let this = ArtifactWebHandler::alloc(mtm).set_ivars(HandlerState {
                preview: Rc::downgrade(self),
                view_token: document.token.clone(),
                bridge_token: bridge_token.clone(),
                shell_started: Cell::new(false),
                document_started: Cell::new(false),
            });
            let handler: Retained<ArtifactWebHandler> =
                nsh_platform_macos::objc2::msg_send![super(this), init];
            controller.addScriptMessageHandler_contentWorld_name(
                nsh_platform_macos::objc2::runtime::ProtocolObject::from_ref(&*handler),
                &world,
                &NSString::from_str("artifact"),
            );
            let bridge = format!(
                "((token, initialMode) => {{ {} }})({}, {});",
                include_str!("artifact_webview.js"),
                json!(bridge_token),
                json!(self.props.borrow().mode(document.initial_mode)),
            );
            controller.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(&bridge),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    false,
                    &world,
                ),
            );
            controller.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(
                        r#"
                    if (location.protocol === "devcroft-artifact:") {
                      for (const api of ["RTCPeerConnection", "webkitRTCPeerConnection",
                                         "RTCIceGatherer", "RTCIceTransport", "WebTransport"]) {
                        Object.defineProperty(globalThis, api, { value: undefined, writable: false, configurable: false });
                      }
                    }
                "#,
                    ),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    false,
                ),
            );
            let web = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                self.container.bounds(),
                &config,
            );
            web.setNavigationDelegate(Some(
                nsh_platform_macos::objc2::runtime::ProtocolObject::from_ref(&*handler),
            ));
            web.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            self.container.addSubview(&web);
            web.loadHTMLString_baseURL(&NSString::from_str(SHELL), None);
            self.current.replace(Some(ActivePreview {
                initial_mode: document.initial_mode,
                initial_reveal: document.reveal,
                web,
                handler,
                world,
                frame: None,
                _scheme: scheme,
            }));
        }
    }

    fn error(&self, token: &str) {
        self.context.emit(
            "error",
            json!({ "token": token, "message": "Could not start the isolated HTML preview." }),
        );
    }
}

struct ArtifactWebView(Rc<Preview>);

#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum ReviewMode {
    Annotate,
    Interact,
}

fn review_mode(value: &Value) -> Option<ReviewMode> {
    ReviewMode::deserialize(value).ok()
}

impl NativeComponent for ArtifactWebView {
    fn view(&self) -> Retained<NSView> {
        self.0.container.clone()
    }

    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        if name == "mode" {
            if let Some(mode) = value.and_then(review_mode) {
                self.0.props.borrow_mut().pending_mode = Some(mode);
                self.0
                    .evaluate(format!("window.__devcroftMode?.({});", json!(mode)));
            }
            return;
        }
        if name == "reveal" {
            let locator = value
                .filter(|v| !v.is_null())
                .and_then(|v| Locator::deserialize(v).ok())
                .filter(Locator::valid);
            self.0.props.borrow_mut().pending_reveal = Some(locator.clone());
            self.0
                .evaluate(format!("window.__devcroftReveal?.({});", json!(locator)));
            return;
        }
        if name != "document" {
            return;
        }
        drop(self.0.pending.take());
        drop(self.0.current.take());
        let Some(value) = value else { return };
        let token = value
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Ok(mut document) = Document::deserialize(value) else {
            self.0.error(token);
            return;
        };
        let Some(scheme) = document.scheme() else {
            self.0.error(token);
            return;
        };
        self.0.pending.replace(Some((document, scheme)));
        load_rules(&self.0);
    }
}

// WebKit and the preview views are main-thread only. Share the initial lookup
// across previews, keeping neither an unmounted view nor an old document alive.
#[derive(Default)]
struct RuleCache {
    rules: Option<Retained<WKContentRuleList>>,
    waiters: Vec<std::rc::Weak<Preview>>,
}

thread_local! {
    static RULE_CACHE: RefCell<RuleCache> = RefCell::default();
}

fn finish_rules(rules: Option<Retained<WKContentRuleList>>) {
    let waiters = RULE_CACHE.with_borrow_mut(|cache| {
        cache.rules = rules.clone();
        std::mem::take(&mut cache.waiters)
    });
    for preview in waiters.into_iter().filter_map(|weak| weak.upgrade()) {
        if let Some((document, scheme)) = preview.pending.take() {
            if let Some(rules) = &rules {
                preview.install(document, scheme, rules);
            } else {
                preview.error(&document.token);
            }
        }
    }
}

fn load_rules(preview: &Rc<Preview>) {
    if let Some(rules) = RULE_CACHE.with_borrow(|cache| cache.rules.clone()) {
        if let Some((document, scheme)) = preview.pending.take() {
            preview.install(document, scheme, &rules);
        }
        return;
    }
    let first = RULE_CACHE.with_borrow_mut(|cache| {
        cache.waiters.push(Rc::downgrade(preview));
        cache.waiters.len() == 1
    });
    if !first {
        return;
    }
    let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(preview.mtm) }) else {
        finish_rules(None);
        return;
    };
    // Both callbacks run on the main thread. Retain the borrowed list before
    // returning to WebKit, and never install a document without the policy.
    let compiled = RcBlock::new(|rules: *mut WKContentRuleList, _: *mut NSError| {
        finish_rules(unsafe { Retained::retain(rules) });
    });
    let compiler = store.clone();
    let lookup = RcBlock::new(move |rules: *mut WKContentRuleList, _: *mut NSError| {
        if let Some(rules) = unsafe { Retained::retain(rules) } {
            finish_rules(Some(rules));
        } else {
            unsafe {
                compiler
                    .compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                        Some(&NSString::from_str(RULE_ID)),
                        Some(&NSString::from_str(RULES)),
                        Some(&compiled),
                    );
            }
        }
    });
    unsafe {
        store.lookUpContentRuleListForIdentifier_completionHandler(
            Some(&NSString::from_str(RULE_ID)),
            Some(&lookup),
        );
    }
}

impl Document {
    fn scheme(&mut self) -> Option<WebUrlScheme> {
        if self.token.is_empty()
            || self.token.len() > 128
            || self.assets.len() > MAX_ASSETS
            || self.content.len() > MAX_FILE_BYTES
            || self.reveal.as_ref().is_some_and(|loc| !loc.valid())
        {
            return None;
        }
        let mut resources = HashMap::new();
        let mut total = 0;
        for asset in self.assets.drain(..) {
            if asset.path.len() > 240
                || !asset
                    .path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
                || asset.path.split('/').any(|p| matches!(p, "" | "." | ".."))
                || asset.mime_type.is_empty()
                || asset.mime_type.len() > 128
                || !asset.mime_type.bytes().all(|b| b.is_ascii_graphic())
                || asset.content_base64.len() > MAX_FILE_BYTES.div_ceil(3) * 4
            {
                return None;
            }
            let bytes = STANDARD.decode(asset.content_base64).ok()?;
            total += bytes.len();
            if bytes.len() > MAX_FILE_BYTES || total > MAX_TOTAL_ASSET_BYTES {
                return None;
            }
            resources.insert(
                format!("{ASSET_ROOT}{}", asset.path),
                WebResource::new(asset.mime_type, bytes),
            );
        }
        let content = std::mem::take(&mut self.content);
        // Preserve standards mode even when the artifact declared its own doctype.
        let content = format!("<!doctype html>{DOCUMENT_POLICY}{content}");
        resources.insert(
            DOCUMENT_URL.to_owned(),
            WebResource::new("text/html", content.into_bytes()),
        );
        WebUrlScheme::new("devcroft-artifact", move |request| {
            let url = request.url().split(['?', '#']).next().unwrap_or_default();
            if let Some(resource) = resources.get(url).filter(|_| request.method() == "GET") {
                request.respond(resource.clone());
            }
        })
        .ok()
    }
}

pub fn register(components: &Components) {
    components.register(
        "devcroft/artifact",
        Rc::new(|context| {
            let mtm = MainThreadMarker::new().expect("native component requires the main thread");
            Box::new(ArtifactWebView(Rc::new(Preview {
                container: NSView::new(mtm),
                current: RefCell::new(None),
                props: RefCell::default(),
                pending: RefCell::default(),
                context,
                mtm,
            })))
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_props_survive_document_defaults_and_preload_clears() {
        let initial = Some(Locator {
            path: vec![1],
            quote: "old".into(),
        });
        let mut props = PreviewProps::default();
        assert_eq!(props.mode(ReviewMode::Interact), ReviewMode::Interact);
        assert_eq!(props.reveal(&initial).as_ref().unwrap().quote, "old");
        props.pending_mode = Some(ReviewMode::Annotate);
        props.pending_reveal = Some(Some(Locator {
            path: vec![2],
            quote: "new".into(),
        }));
        assert_eq!(props.mode(ReviewMode::Interact), ReviewMode::Annotate);
        assert_eq!(props.reveal(&initial).as_ref().unwrap().quote, "new");
        props.pending_reveal = Some(None);
        assert!(props.reveal(&initial).is_none());
    }

    #[test]
    fn bridge_only_accepts_the_artifact_subframe() {
        assert!(is_document_frame(false, Some(DOCUMENT_URL)));
        assert!(!is_document_frame(true, Some(DOCUMENT_URL)));
        assert!(!is_document_frame(true, Some("about:blank")));
        assert!(!is_document_frame(false, None));
        assert!(!is_document_frame(
            false,
            Some("devcroft-artifact://assets/index.html")
        ));
        assert!(!is_document_frame(
            false,
            Some("devcroft-artifact://document/index.html?other")
        ));
        let ready = Message::Ready {
            token: "previous".into(),
        };
        assert!(!ready.valid("current"));
    }

    #[test]
    fn mode_and_selection_require_valid_values() {
        assert_eq!(review_mode(&json!("interact")), Some(ReviewMode::Interact));
        assert_eq!(review_mode(&json!("annotate")), Some(ReviewMode::Annotate));
        assert!(review_mode(&json!("other")).is_none());
        assert!(review_mode(&json!(true)).is_none());
        let msg: Message = serde_json::from_value(
            json!({"kind":"selection","token":"a","selection":{"path":[0],"quote":"ok"}}),
        )
        .unwrap();
        assert!(msg.valid("a"));
        assert!(!msg.valid("b"));
        assert!(
            !Message::Selection {
                token: "a".into(),
                selection: Some(Locator {
                    path: vec![0; 25],
                    quote: "ok".into()
                })
            }
            .valid("a")
        );
    }
}
