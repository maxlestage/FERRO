//! Tokens, reset, typography and the pieces every section uses.

pub const CSS: &str = r###"
:root{
--bg:#0a0908;--bg-2:#0f0d0b;--panel:#15120f;--panel-2:#1c1814;
--line:rgba(255,232,208,.09);--line-2:rgba(255,232,208,.18);
--text:#f7f2ec;--muted:#b5aa9d;--dim:#857b70;
--fire:#ff6a1f;--amber:#ffb23f;--gold:#ffd89a;--ember:#e03a1a;--ok:#5fe39b;--steel:#8fb8ff;
--grad:linear-gradient(120deg,#ffc35a,#ff6a1f 48%,#e03a1a);
--r:18px;--r-sm:12px;--pad:max(20px,env(safe-area-inset-left),env(safe-area-inset-right));--nav:calc(60px + env(safe-area-inset-top));
--ease:cubic-bezier(.2,.8,.2,1);--spring:cubic-bezier(.34,1.56,.64,1);
--font:ui-sans-serif,system-ui,-apple-system,"Segoe UI",Roboto,"Helvetica Neue",Arial,sans-serif;
--mono:ui-monospace,"SF Mono",SFMono-Regular,Menlo,Consolas,"Liberation Mono",monospace;
--t0:0s;
color-scheme:dark;
}
*,*::before,*::after{box-sizing:border-box;min-width:0}
html{-webkit-text-size-adjust:100%;text-size-adjust:100%;scroll-behavior:smooth;scroll-padding-top:calc(var(--nav) + 12px);max-width:100%;overflow-x:clip;background:var(--bg)}
body{margin:0;max-width:100%;overflow-x:clip;background:var(--bg);color:var(--text);font-family:var(--font);font-size:16px;line-height:1.6;-webkit-font-smoothing:antialiased;-webkit-tap-highlight-color:transparent}
@supports not (overflow-x:clip){html,body{overflow-x:hidden}}
h1,h2,h3,p,ul,ol,pre,figure{margin:0}
ul,ol{padding:0;list-style:none}
a{color:inherit;text-decoration:none}
button{font:inherit;color:inherit;background:none;border:0;padding:0;cursor:pointer}
svg,canvas,img{display:block;max-width:100%}
code,pre{font-family:var(--mono)}
::selection{background:var(--fire);color:#160a03}
:focus-visible{outline:2px solid var(--amber);outline-offset:3px;border-radius:6px}
.sr-only{position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip-path:inset(50%);white-space:nowrap;border:0}
.skip{position:fixed;left:12px;top:-60px;z-index:200;padding:10px 14px;border-radius:10px;background:var(--amber);color:#160a03;font-weight:700;transition:top .2s}
.skip:focus{top:12px}
.site{position:relative;isolation:isolate;overflow-x:clip}
.site::before{content:"";position:fixed;inset:0;z-index:-1;pointer-events:none;opacity:.05;background-image:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='160' height='160'%3E%3Cfilter id='n'%3E%3CfeTurbulence type='fractalNoise' baseFrequency='.9' numOctaves='2' stitchTiles='stitch'/%3E%3C/filter%3E%3Crect width='100%25' height='100%25' filter='url(%23n)'/%3E%3C/svg%3E")}
.wrap{width:100%;max-width:1180px;margin-inline:auto;padding-inline:var(--pad)}
.wrap--narrow{max-width:780px}

/* ----- Icons and brand ----- */
.icon{width:1.25em;height:1.25em;flex:none;fill:none;stroke:currentColor;stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round}
.icon--fill{fill:currentColor;stroke:none}
.mark{width:34px;height:34px;flex:none;border-radius:9px;box-shadow:0 6px 22px -6px rgba(255,106,31,.7)}
.wm{width:100%;height:auto;overflow:visible}
.wm__l{stroke-linecap:butt;stroke-linejoin:miter}

/* ----- Buttons and chips ----- */
.btn{position:relative;display:inline-flex;align-items:center;justify-content:center;gap:10px;min-height:48px;padding:12px 22px;border-radius:999px;font-weight:700;font-size:15px;line-height:1.2;text-align:center;overflow:hidden;transition:transform .35s var(--spring),box-shadow .35s var(--ease),border-color .3s,background .3s;touch-action:manipulation}
.btn:active{transform:scale(.96)}
.btn--fire{background:var(--grad);background-size:180% 180%;color:#1a0c04;box-shadow:0 10px 34px -10px rgba(255,106,31,.85),inset 0 1px 0 rgba(255,255,255,.35);animation:molten 6s ease-in-out infinite}
.btn--fire::after{content:"";position:absolute;inset:0;background:linear-gradient(105deg,transparent 35%,rgba(255,255,255,.5) 50%,transparent 65%);transform:translateX(-120%);animation:sheen 3.6s var(--ease) infinite}
.btn--fire .icon{transition:transform .35s var(--spring)}
.btn--ghost{border:1px solid var(--line-2);background:rgba(255,232,208,.04);backdrop-filter:blur(8px);-webkit-backdrop-filter:blur(8px)}
.btn--sm{min-height:42px;padding:9px 16px;font-size:14px}
.btn--lg{min-height:54px;padding:14px 26px;font-size:16px}
@media (hover:hover){
.btn--fire:hover{transform:translateY(-2px);box-shadow:0 16px 44px -10px rgba(255,106,31,1),inset 0 1px 0 rgba(255,255,255,.35)}
.btn--fire:hover .icon{transform:translateX(4px)}
.btn--ghost:hover{border-color:var(--amber);background:rgba(255,178,63,.08);transform:translateY(-2px)}
}
.chips{display:flex;flex-wrap:wrap;gap:8px}
.chip{display:inline-flex;align-items:center;gap:7px;padding:6px 12px;border:1px solid var(--line-2);border-radius:999px;background:rgba(255,232,208,.03);color:var(--muted);font-size:12.5px;font-weight:600;line-height:1.3;white-space:nowrap}
.chip .icon{width:14px;height:14px;color:var(--amber)}
.chip--live{max-width:100%;white-space:normal;color:var(--gold);border-color:rgba(255,178,63,.4);background:rgba(255,178,63,.08)}
.dot{width:8px;height:8px;border-radius:50%;background:var(--amber);box-shadow:0 0 0 0 rgba(255,178,63,.7);animation:ping 1.8s ease-out infinite}
.note{color:var(--dim);font-size:12.5px;line-height:1.5}

/* ----- Sections ----- */
.section{position:relative;padding-block:72px}
.section::before{content:"";position:absolute;left:var(--pad);right:var(--pad);top:0;height:1px;background:linear-gradient(90deg,transparent,var(--line-2),transparent)}
.head{margin-bottom:36px;max-width:760px}
.eyebrow{display:flex;align-items:center;gap:10px;margin-bottom:14px;color:var(--amber);font-family:var(--mono);font-size:12px;font-weight:600;letter-spacing:.14em;text-transform:uppercase}
.eyebrow__num{display:inline-grid;place-items:center;min-width:30px;height:24px;padding-inline:6px;border:1px solid rgba(255,178,63,.45);border-radius:7px;color:var(--gold);letter-spacing:.04em}
.eyebrow__line{flex:none;width:28px;height:1px;background:var(--grad)}
.head__title{font-size:clamp(1.75rem,7.2vw,3.1rem);line-height:1.08;letter-spacing:-.03em;font-weight:800;text-wrap:balance}
.head__lead{margin-top:14px;color:var(--muted);font-size:clamp(1rem,3.9vw,1.14rem);text-wrap:pretty}

/* ----- Cards, panels, windows ----- */
.card,.panel,.window{position:relative;border:1px solid var(--line);border-radius:var(--r);background:linear-gradient(180deg,var(--panel-2),var(--panel))}
.card{padding:20px;overflow:hidden;transition:transform .45s var(--ease),border-color .35s}
.card::before{content:"";position:absolute;inset:0;border-radius:inherit;pointer-events:none;opacity:0;background:radial-gradient(260px circle at var(--mx,50%) var(--my,0%),rgba(255,106,31,.2),transparent 65%);transition:opacity .45s}
.card.is-lit::before{opacity:1}
.card.is-lit{border-color:rgba(255,178,63,.4)}
.card h3{font-size:1.06rem;line-height:1.3;letter-spacing:-.01em}
.card p{margin-top:6px;color:var(--muted);font-size:.94rem;line-height:1.55}
@media (hover:hover){.card:hover{transform:translateY(-4px);border-color:rgba(255,178,63,.4)}.card:hover::before{opacity:1}}
.panel{overflow:hidden}
.panel__bar{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:11px 14px;border-bottom:1px solid var(--line);color:var(--muted);font-size:12.5px;font-family:var(--mono);overflow-wrap:anywhere}
.panel__bar code{color:var(--gold)}
.window{overflow:hidden;box-shadow:0 30px 80px -30px rgba(0,0,0,.9),0 0 0 1px rgba(255,255,255,.02)}
.window__bar{display:flex;align-items:center;gap:10px;min-height:40px;padding:8px 12px;border-bottom:1px solid var(--line);background:rgba(255,232,208,.03)}
.window__dots{display:flex;gap:6px;flex:none}
.window__dots i{width:10px;height:10px;border-radius:50%;background:#3a332c}
.window__dots i:nth-child(1){background:#e0593a}
.window__dots i:nth-child(2){background:#ffb23f}
.window__dots i:nth-child(3){background:#5fe39b}
.window__title{flex:1;color:var(--dim);font-family:var(--mono);font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}

/* ----- Layout helpers ----- */
.grid{display:grid;gap:14px}
.duo{display:grid;gap:28px;align-items:center}
.checks{display:grid;gap:10px}
.checks li{display:flex;align-items:flex-start;gap:12px;color:var(--text);font-size:.98rem;line-height:1.45}
.checks__box{display:grid;place-items:center;flex:none;width:24px;height:24px;margin-top:1px;border:1px solid rgba(95,227,155,.4);border-radius:8px;background:rgba(95,227,155,.08);color:var(--ok)}
.checks__box .icon{width:14px;height:14px;stroke-width:2.6}
.checks__box path{stroke-dasharray:1;stroke-dashoffset:0}
.js .checks li .checks__box path{stroke-dashoffset:1;transition:stroke-dashoffset .5s var(--ease) calc(var(--d,0ms) + .25s)}
.js .checks li.in .checks__box path{stroke-dashoffset:0}
.cli{display:grid;gap:8px}
.cli li{display:flex;gap:10px;padding:11px 14px;border:1px solid var(--line);border-radius:var(--r-sm);background:var(--bg-2);font-family:var(--mono);font-size:12.5px;line-height:1.5}
.cli__prompt{flex:none;color:var(--fire);font-weight:700}
.cli code{color:var(--gold);overflow-wrap:anywhere}

/* ----- Reveals: hidden only once the browser bundle runs ----- */
.js [data-reveal]{opacity:0;transform:translate3d(0,26px,0);transition:opacity .75s var(--ease) var(--d,0ms),transform .85s var(--ease) var(--d,0ms),filter .85s var(--ease) var(--d,0ms);will-change:opacity,transform}
.js [data-reveal=left]{transform:translate3d(-22px,0,0)}
.js [data-reveal=zoom]{transform:scale(.9)}
.js [data-reveal=blur]{filter:blur(14px);transform:translate3d(0,16px,0)}
.js [data-reveal].in{opacity:1;transform:none;filter:none}
.js [data-reveal=lines],.js [data-reveal=draw]{opacity:1;transform:none}
.js .card[data-reveal] .icon:not(.icon--fill) path{stroke-dasharray:1;stroke-dashoffset:1;transition:stroke-dashoffset 1.2s var(--ease) calc(var(--d,0ms) + .25s)}
.js .card[data-reveal].in .icon:not(.icon--fill) path{stroke-dashoffset:0}
.js .eyebrow[data-reveal] .eyebrow__line{transform:scaleX(0);transform-origin:left;transition:transform .9s var(--ease) .25s}
.js .eyebrow[data-reveal].in .eyebrow__line{transform:none}
.js [data-live]:not(.live) *{animation-play-state:paused!important}

/* ----- Keyframes shared by several parts ----- */
@keyframes molten{0%,100%{background-position:0% 50%}50%{background-position:100% 50%}}
@keyframes sheen{0%,55%{transform:translateX(-120%)}100%{transform:translateX(120%)}}
@keyframes ping{0%{box-shadow:0 0 0 0 rgba(255,178,63,.7)}100%{box-shadow:0 0 0 10px rgba(255,178,63,0)}}
@keyframes spin{to{transform:rotate(360deg)}}
@keyframes blink{0%,49%{opacity:1}50%,100%{opacity:0}}
@keyframes draw{to{stroke-dashoffset:0}}
@keyframes rise{from{opacity:0;transform:translate3d(0,22px,0)}to{opacity:1;transform:none}}
@keyframes fade{from{opacity:0}to{opacity:1}}
@keyframes float{0%,100%{transform:translate3d(0,0,0)}50%{transform:translate3d(0,-10px,0)}}
@keyframes glow{0%,100%{opacity:.55}50%{opacity:1}}
@keyframes spark{to{transform:translate(var(--dx),var(--dy)) scale(0);opacity:0}}
.spark{position:fixed;z-index:300;width:6px;height:6px;margin:-3px 0 0 -3px;border-radius:50%;background:var(--amber);box-shadow:0 0 10px 2px rgba(255,138,31,.9);pointer-events:none;animation:spark .7s var(--ease) forwards}

@media (min-width:640px){
:root{--pad:28px}
.section{padding-block:96px}
.head{margin-bottom:48px}
.card{padding:24px}
.checks--two{grid-template-columns:1fr 1fr}
}
@media (min-width:900px){
:root{--pad:max(40px,env(safe-area-inset-left),env(safe-area-inset-right));--nav:calc(68px + env(safe-area-inset-top))}
.section{padding-block:120px}
.duo{grid-template-columns:1fr 1fr;gap:56px}
}
@media (prefers-reduced-motion:reduce){
html{scroll-behavior:auto}
*,*::before,*::after{animation-duration:.01ms!important;animation-delay:0s!important;animation-iteration-count:1!important;transition-duration:.01ms!important;transition-delay:0s!important}
.js [data-reveal]{opacity:1;transform:none;filter:none}
}
"###;
