//! One block per section of the home page, in the order of the page.

pub const CSS: &str = r###"
/* ----- Vision ----- */
.vision__more{max-width:760px;margin-bottom:32px;color:var(--muted);font-size:1rem;text-wrap:pretty}
.pillars{display:grid;gap:14px}
.pillar{padding-bottom:26px}
.pillar__icon{display:grid;place-items:center;width:46px;height:46px;margin-bottom:14px;border-radius:14px;background:var(--grad);color:#1a0c04;box-shadow:0 10px 26px -10px rgba(255,106,31,.9);animation:float 5s ease-in-out infinite}
.pillar:nth-child(2) .pillar__icon{animation-delay:-1.2s}
.pillar:nth-child(3) .pillar__icon{animation-delay:-2.4s}
.pillar:nth-child(4) .pillar__icon{animation-delay:-3.6s}
.pillar__icon .icon{width:22px;height:22px;stroke-width:2.2}
.pillar h3{font-size:1.25rem}
.pillar__num{position:absolute;right:16px;top:10px;color:rgba(255,232,208,.07);font-size:56px;font-weight:900;line-height:1;letter-spacing:-.04em;pointer-events:none}
.stats{display:grid;grid-template-columns:1fr 1fr;gap:1px;margin-top:28px;border:1px solid var(--line);border-radius:var(--r);background:var(--line);overflow:hidden}
.stat{display:grid;align-content:start;gap:4px;padding:20px 16px;background:var(--bg-2)}
.stat:last-child{grid-column:1 / -1}
.stat__value{font-size:clamp(2.2rem,11vw,3.4rem);font-weight:900;line-height:1;letter-spacing:-.04em;background:var(--grad);-webkit-background-clip:text;background-clip:text;color:transparent;font-variant-numeric:tabular-nums}
.stat__unit{font-size:.55em}
.stat__label{color:var(--muted);font-size:13px;line-height:1.35}

/* ----- Features ----- */
.feature{display:grid;grid-template-columns:auto 1fr;gap:2px 14px;align-items:start;padding:16px}
.feature__top{grid-row:1 / span 2}
.feature h3{padding-right:26px}
.feature__num{position:absolute;right:14px;top:14px}
.feature__icon{display:grid;place-items:center;width:44px;height:44px;border:1px solid rgba(255,178,63,.35);border-radius:13px;background:rgba(255,178,63,.08);color:var(--amber);transition:transform .5s var(--spring),background .3s,color .3s}
.feature__icon .icon{width:22px;height:22px}
.feature__num{color:var(--dim);font-family:var(--mono);font-size:12px}
.feature.is-lit .feature__icon{transform:rotate(-8deg) scale(1.1);background:var(--grad);color:#1a0c04}
@media (hover:hover){.feature:hover .feature__icon{transform:rotate(-8deg) scale(1.1);background:var(--grad);color:#1a0c04}}

/* ----- Catalog ----- */
.catalog{display:grid;gap:16px;min-width:0}
.catalog__bar{display:grid;gap:10px}
.catalog__search{width:100%;min-width:0;min-height:48px;padding:12px 16px;border:1px solid var(--line-2);border-radius:14px;background:rgba(255,232,208,.04);color:var(--text);font:inherit;font-size:16px;transition:border-color .2s,box-shadow .3s}
.catalog__search::placeholder{color:var(--dim);text-overflow:ellipsis}
.catalog__search{text-overflow:ellipsis}
.catalog__search:focus{outline:none;border-color:var(--amber);box-shadow:0 0 0 3px rgba(255,178,63,.18)}
.catalog__count{color:var(--muted);font-family:var(--mono);font-size:13px}
.catalog__list{display:grid;grid-template-columns:minmax(0,1fr);gap:12px;margin:0;padding:0;list-style:none}
.pkg{display:grid;gap:8px;align-content:start;min-width:0;padding:16px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg-2);overflow-wrap:anywhere;transition:border-color .25s,transform .35s var(--spring)}
@media (hover:hover){.pkg:hover{border-color:var(--amber);transform:translateY(-2px)}}
.pkg.is-hidden,.catalog__empty.is-hidden{display:none}
.pkg__head{display:flex;flex-wrap:wrap;align-items:baseline;gap:4px 10px}
.pkg__name{font-size:1.1rem}
.pkg__version{color:var(--amber);font-family:var(--mono);font-size:13px}
.pkg__text{color:var(--muted);font-size:.95rem}
.pkg__meta{font-size:13px;min-width:0}
.pkg__meta code{display:inline-block;max-width:100%;padding:2px 8px;border-radius:8px;background:rgba(255,232,208,.06);font-family:var(--mono);font-size:12.5px;overflow-wrap:anywhere}
.pkg__meta--dim{color:var(--dim);font-family:var(--mono)}
.pkg__built{color:var(--amber);font-size:12.5px}
.catalog__empty{color:var(--muted)}
@media (min-width:640px){.catalog__bar{grid-template-columns:minmax(0,1fr) auto;align-items:center}.catalog__list{grid-template-columns:repeat(2,minmax(0,1fr))}}
@media (min-width:1024px){.catalog__list{grid-template-columns:repeat(3,minmax(0,1fr))}}

/* ----- Commands ----- */
.explorer{display:grid;gap:20px}
.explorer__list{display:flex;flex-wrap:wrap;gap:8px}
.cmd{min-height:40px;padding:8px 14px;border:1px solid var(--line-2);border-radius:999px;background:rgba(255,232,208,.03);color:var(--muted);font-family:var(--mono);font-size:13px;font-weight:600;transition:transform .3s var(--spring),color .2s,border-color .2s,background .25s,box-shadow .3s;touch-action:manipulation}
.cmd:active{transform:scale(.94)}
.cmd.is-active{border-color:transparent;background:var(--grad);color:#1a0c04;box-shadow:0 8px 24px -8px rgba(255,106,31,.9)}
@media (hover:hover){.cmd:not(.is-active):hover{color:var(--text);border-color:var(--amber);transform:translateY(-2px)}}
.explorer__stage{display:grid;gap:12px}
.explorer__about{display:grid;gap:6px;min-height:76px;align-content:start}
.explorer__name{justify-self:start;padding:4px 10px;border-radius:8px;background:rgba(255,178,63,.1);color:var(--gold);font-size:14px;font-weight:700}
.explorer__text{color:var(--text);font-size:1.08rem;font-weight:600;line-height:1.35}
.explorer__count{flex:none;color:var(--dim);font-family:var(--mono);font-size:11.5px}
.term--explorer .term__body{min-height:calc(13 * 1.75em + 28px)}

/* ----- Interactive demo ----- */
.demo__preview{position:relative;display:block;max-width:420px;width:100%;margin-inline:auto}
.demo__halo{position:absolute;inset:14%;z-index:-1;border-radius:40px;background:conic-gradient(from 90deg,rgba(255,178,63,.5),rgba(224,58,26,.08),rgba(255,106,31,.5),rgba(255,178,63,.08),rgba(255,178,63,.5));filter:blur(34px);opacity:.5;animation:spin 16s linear infinite}
.mock{position:relative;display:grid;gap:9px;padding:14px;border:1px solid var(--line-2);border-radius:22px;background:var(--bg-2);box-shadow:0 30px 80px -30px rgba(0,0,0,.9);transform:perspective(900px) rotateX(var(--rx,0deg)) rotateY(var(--ry,0deg));transition:transform .5s var(--ease),border-color .3s;overflow:hidden}
.mock__tabs{display:flex;gap:6px;margin-bottom:3px}
.mock__tabs i{height:26px;flex:1;border-radius:999px;background:var(--panel-2)}
.mock__tabs i.is-active{background:var(--grad)}
.mock__row{display:flex;align-items:center;gap:10px;padding:11px 12px;border:1px solid var(--line);border-radius:14px;background:var(--panel)}
.mock__text{display:grid;gap:6px;flex:1}
.mock__text code{color:var(--gold);font-size:13px;font-weight:700}
.mock__text>i{width:74%;height:7px;border-radius:7px;background:var(--line-2)}
.mock__bar{display:none;height:8px;border-radius:8px;background:var(--line);overflow:hidden}
.mock__bar i{display:block;height:100%;border-radius:8px;background:var(--grad);transform-origin:left;animation:mock-bar 5s var(--ease) infinite}
.mock__button{flex:none;width:68px;height:30px;border-radius:10px;background:var(--grad)}
.mock__row--done .mock__button{width:22px;height:22px;border-radius:50%;background:rgba(95,227,155,.16);border:2px solid var(--ok)}
.mock__row--busy .mock__bar{display:block}
.mock__row--busy .mock__button{display:none}
.mock__row--idle .mock__button{animation:mock-press 5s var(--ease) infinite}
.mock__term{display:grid;gap:3px;margin-top:3px;padding:11px 12px;border-radius:12px;background:var(--bg);font-size:11.5px}
.mock__line{color:var(--muted);white-space:nowrap;overflow:hidden;animation:mock-type 5s steps(24) infinite}
.mock__line--ok{color:var(--ok);animation-name:mock-ok;animation-timing-function:linear}
.mock__tap{position:absolute;right:38px;top:186px;width:26px;height:26px;border-radius:50%;border:2px solid var(--text);opacity:0;animation:mock-tap 5s var(--ease) infinite}
@keyframes mock-bar{0%,8%{transform:scaleX(0)}70%,94%{transform:scaleX(1)}100%{transform:scaleX(0)}}
@keyframes mock-type{0%{max-width:0}30%,94%{max-width:100%}100%{max-width:0}}
@keyframes mock-ok{0%,70%{opacity:0}76%,94%{opacity:1}100%{opacity:0}}
@keyframes mock-press{0%,78%{transform:scale(1);filter:none}84%{transform:scale(.9);filter:brightness(1.4)}90%,100%{transform:scale(1);filter:none}}
@keyframes mock-tap{0%,74%{opacity:0;transform:scale(1.6)}84%{opacity:.9;transform:scale(1)}94%,100%{opacity:0;transform:scale(.6)}}
.demo__side{display:grid;gap:24px;justify-items:start}
.demo__side .btn{width:100%}
@media (hover:hover){.demo__preview:hover .mock{border-color:var(--amber)}}

/* ----- Smart installation ----- */
.pipe{display:grid;grid-template-columns:repeat(4,1fr);margin-bottom:28px;padding:22px 6px 18px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg-2)}
.pipe__step{position:relative;display:grid;justify-items:center;gap:10px}
.pipe__node{position:relative;z-index:1;display:grid;place-items:center;width:44px;height:44px;border:1px solid var(--line-2);border-radius:50%;background:var(--panel-2);color:var(--muted);font-family:var(--mono);font-size:14px;font-weight:700;animation:pipe-node 6s linear calc(var(--i) * 1.5s) infinite}
.pipe__ring{position:absolute;inset:-6px;border:2px solid var(--amber);border-radius:50%;opacity:0;animation:pipe-ring 6s linear calc(var(--i) * 1.5s) infinite}
.pipe__label{font-size:11.5px;font-weight:700;line-height:1.25;text-align:center;overflow-wrap:anywhere;animation:pipe-label 6s linear calc(var(--i) * 1.5s) infinite;color:var(--muted)}
.pipe__link{position:absolute;top:21px;left:calc(50% + 28px);width:calc(100% - 56px);height:2px;border-radius:2px;background:var(--line-2);overflow:hidden}
.pipe__link::after{content:"";position:absolute;inset:0;background:var(--grad);transform:translateX(-101%);animation:pipe-flow 6s linear calc(var(--i) * 1.5s) infinite}
.pipe__step:last-child .pipe__link{display:none}
@keyframes pipe-node{0%,24%{background:var(--fire);color:#1a0c04;border-color:transparent;box-shadow:0 0 24px rgba(255,106,31,.8)}25%,100%{background:var(--panel-2);color:var(--muted);border-color:var(--line-2);box-shadow:none}}
@keyframes pipe-ring{0%{opacity:.9;transform:scale(.8)}24%{opacity:0;transform:scale(1.45)}100%{opacity:0;transform:scale(1.45)}}
@keyframes pipe-label{0%,24%{color:var(--text)}25%,100%{color:var(--muted)}}
@keyframes pipe-flow{0%,8%{transform:translateX(-101%)}25%{transform:translateX(0)}32%,100%{transform:translateX(101%)}}
.source{display:flex;gap:14px;align-items:flex-start}
.source__icon{display:grid;place-items:center;flex:none;width:42px;height:42px;border-radius:12px;background:rgba(255,178,63,.1);color:var(--amber)}
.source__icon .icon{width:21px;height:21px}
.source p{margin-top:3px}

/* ----- Dependencies ----- */
.resolver__panel{padding-bottom:10px}
.graph{width:100%;height:auto;padding:10px 8px 0}
.graph__edge{fill:none;stroke:var(--line-2);stroke-width:1.6;stroke-dasharray:1;stroke-dashoffset:1;animation:edge 9s var(--ease) calc(var(--i) * .25s) infinite}
.graph__pulse{fill:var(--amber);filter:drop-shadow(0 0 4px rgba(255,138,31,.9))}
.graph__node rect{fill:var(--panel-2);stroke:var(--line-2);stroke-width:1.2;animation:node 9s var(--ease) calc(1.6s + var(--i) * .5s) infinite}
.graph__node--asked rect{stroke:rgba(255,178,63,.6)}
.graph__node>text{fill:var(--text);font-family:var(--mono);font-size:12.5px;font-weight:600}
.graph__order{opacity:0;transform-box:fill-box;transform-origin:center;animation:order 9s var(--spring) calc(1.6s + var(--i) * .5s) infinite}
.graph__order circle{fill:var(--ok)}
.graph__order text{fill:#062414;font-family:var(--mono);font-size:10.5px;font-weight:800}
@keyframes edge{0%{stroke-dashoffset:1}14%,92%{stroke-dashoffset:0}100%{stroke-dashoffset:1}}
@keyframes node{0%,2%{fill:var(--panel-2)}6%{fill:#3d2a12;stroke:var(--amber)}12%,60%{fill:#12261b;stroke:rgba(95,227,155,.7)}70%,100%{fill:var(--panel-2)}}
@keyframes order{0%,3%{opacity:0;transform:scale(0)}9%,58%{opacity:1;transform:scale(1)}66%,100%{opacity:0;transform:scale(0)}}

/* ----- Formulas ----- */
.code{position:relative}
.code__body{padding:14px;font-size:12px;line-height:1.7;white-space:pre-wrap;overflow-wrap:anywhere;counter-reset:line}
.code__line{display:block;padding-left:2.4em;text-indent:-2.4em;counter-increment:line}
.code__line::before{content:counter(line);display:inline-block;width:1.6em;margin-right:.8em;color:var(--dim);text-align:right;text-indent:0;opacity:.6}
.js [data-reveal=lines] .code__line{opacity:0;transform:translate3d(-10px,0,0);transition:opacity .5s var(--ease) calc(var(--i) * 45ms),transform .5s var(--ease) calc(var(--i) * 45ms)}
.js [data-reveal=lines].in .code__line{opacity:1;transform:none}
.tok-section{color:var(--fire);font-weight:700}
.tok-key{color:var(--steel)}
.tok-string{color:var(--gold)}
.code__scan{position:absolute;left:0;right:0;top:40px;height:54px;pointer-events:none;background:linear-gradient(180deg,transparent,rgba(255,138,31,.13),transparent);animation:scan 5.5s ease-in-out infinite}
@keyframes scan{0%{transform:translate3d(0,0,0);opacity:0}10%{opacity:1}90%{opacity:1}100%{transform:translate3d(0,420px,0);opacity:0}}
.formula__side{display:grid;gap:18px;align-content:start}
.fields{display:flex;flex-wrap:wrap;gap:8px}
.field{padding:8px 13px;border:1px solid var(--line-2);border-radius:10px;background:var(--bg-2);color:var(--text);font-size:13.5px;font-weight:600;line-height:1.3;animation:field 7s ease-in-out calc(var(--i) * .5s) infinite}
@keyframes field{0%,6%{border-color:var(--amber);color:var(--gold);box-shadow:0 0 18px -4px rgba(255,138,31,.8)}14%,100%{border-color:var(--line-2);color:var(--text);box-shadow:none}}

/* ----- Repositories ----- */
.orbit{--r:min(32vw,128px);position:relative;display:grid;place-items:center;width:min(100%,340px);aspect-ratio:1;margin-inline:auto}
.orbit__ring{position:absolute;border:1px dashed var(--line-2);border-radius:50%}
.orbit__ring--1{width:calc(var(--r) * 2);height:calc(var(--r) * 2);animation:spin 40s linear infinite}
.orbit__ring--2{width:calc(var(--r) * 1.2);height:calc(var(--r) * 1.2);border-style:solid;border-color:var(--line);animation:spin 26s linear infinite reverse}
.orbit__hub{position:relative;z-index:1;display:grid;justify-items:center;gap:2px;place-content:center;width:86px;height:86px;border-radius:50%;background:var(--grad);color:#1a0c04;font-family:var(--mono);font-size:11.5px;font-weight:800;box-shadow:0 0 0 10px rgba(255,106,31,.1),0 0 60px rgba(255,106,31,.6);animation:hub 3.2s ease-in-out infinite}
.orbit__hub .icon{width:24px;height:24px;stroke-width:2.1}
@keyframes hub{0%,100%{box-shadow:0 0 0 8px rgba(255,106,31,.12),0 0 50px rgba(255,106,31,.5)}50%{box-shadow:0 0 0 18px rgba(255,106,31,.04),0 0 80px rgba(255,106,31,.8)}}
.orbit__spin{position:absolute;left:50%;top:50%;width:0;height:0;animation:spin 30s linear infinite}
.orbit__item{position:absolute;left:0;top:0;width:0;height:0;transform:rotate(calc(var(--i) * 72deg)) translateY(calc(var(--r) * -1))}
.orbit__item span{position:absolute;left:0;top:0;display:block;padding:6px 11px;border:1px solid rgba(255,178,63,.45);border-radius:999px;background:var(--panel-2);color:var(--gold);font-family:var(--mono);font-size:11.5px;font-weight:700;white-space:nowrap;translate:-50% -50%;rotate:calc(var(--i) * -72deg);animation:unspin 30s linear infinite}
@keyframes unspin{to{transform:rotate(-360deg)}}
.taps__side{display:grid;gap:22px}

/* ----- Security ----- */
.vault{display:grid;justify-items:center;gap:14px;padding:30px 18px 24px}
.vault__rays{position:absolute;left:50%;top:38%;width:130%;aspect-ratio:1;translate:-50% -50%;border-radius:50%;background:repeating-conic-gradient(from 0deg,rgba(255,178,63,.09) 0deg 6deg,transparent 6deg 18deg);-webkit-mask-image:radial-gradient(circle,#000 10%,transparent 62%);mask-image:radial-gradient(circle,#000 10%,transparent 62%);animation:spin 50s linear infinite;pointer-events:none}
.vault__shield{position:relative;width:min(46%,170px);height:auto;overflow:visible;filter:drop-shadow(0 14px 40px rgba(255,106,31,.5));animation:float 6s ease-in-out infinite}
.vault__outline{fill:none;stroke:var(--amber);stroke-width:3;stroke-linejoin:round;stroke-dasharray:1;animation:outline 6s var(--ease) infinite}
.vault__fill{fill:rgba(255,138,31,.14);stroke:rgba(255,178,63,.3);stroke-width:1}
.vault__check{fill:none;stroke:var(--ok);stroke-width:7;stroke-linecap:round;stroke-linejoin:round;stroke-dasharray:1;animation:tick 6s var(--ease) infinite}
@keyframes outline{0%{stroke-dashoffset:1}30%,100%{stroke-dashoffset:0}}
@keyframes tick{0%,45%{stroke-dashoffset:1}60%,100%{stroke-dashoffset:0}}
.vault__scan{position:absolute;left:8%;right:8%;top:0;height:2px;background:linear-gradient(90deg,transparent,var(--amber),transparent);box-shadow:0 0 18px 3px rgba(255,138,31,.6);animation:vault-scan 6s ease-in-out infinite}
@keyframes vault-scan{0%{transform:translate3d(0,20px,0);opacity:0}8%{opacity:1}42%{transform:translate3d(0,210px,0);opacity:1}50%,100%{transform:translate3d(0,210px,0);opacity:0}}
.vault__hash{position:relative;display:flex;flex-wrap:wrap;justify-content:center;gap:8px;max-width:100%;padding:9px 12px;border:1px solid var(--line-2);border-radius:10px;background:var(--bg);font-family:var(--mono);font-size:12px}
.vault__algo{color:var(--dim)}
.vault__hash code{color:var(--gold);overflow-wrap:anywhere;font-variant-numeric:tabular-nums}
.vault__ok{position:relative;display:inline-flex;align-items:center;gap:8px;padding:7px 14px;border-radius:999px;background:rgba(95,227,155,.1);border:1px solid rgba(95,227,155,.4);color:var(--ok);font-size:13.5px;font-weight:700;animation:verified 6s var(--spring) infinite}
@keyframes verified{0%,50%{opacity:0;transform:scale(.8)}60%,100%{opacity:1;transform:scale(1)}}

/* ----- Services ----- */
.svc{display:grid}
.svc__row{display:flex;align-items:center;gap:12px;padding:15px 14px;border-bottom:1px solid var(--line)}
.svc__dot{flex:none;width:10px;height:10px;border-radius:50%;background:var(--ok);animation:svc-dot 9s linear calc(var(--i) * -3s) infinite}
.svc__name{flex:1;color:var(--text);font-size:14px;font-weight:600;overflow-wrap:anywhere}
.svc__state{position:relative;display:grid;justify-items:end;color:var(--muted);font-size:12.5px}
.svc__on,.svc__off{grid-area:1 / 1;white-space:nowrap}
.svc__on{color:var(--ok);animation:svc-on 9s linear calc(var(--i) * -3s) infinite}
.svc__off{opacity:0;animation:svc-off 9s linear calc(var(--i) * -3s) infinite}
.svc__switch{position:relative;flex:none;width:42px;height:24px;border-radius:999px;background:rgba(95,227,155,.25);animation:svc-track 9s linear calc(var(--i) * -3s) infinite}
.svc__switch i{position:absolute;left:3px;top:3px;width:18px;height:18px;border-radius:50%;background:#fff;transform:translateX(18px);animation:svc-knob 9s var(--spring) calc(var(--i) * -3s) infinite}
@keyframes svc-knob{0%,58%{transform:translateX(18px)}64%,92%{transform:translateX(0)}98%,100%{transform:translateX(18px)}}
@keyframes svc-track{0%,58%{background:rgba(95,227,155,.3)}64%,92%{background:rgba(255,232,208,.12)}98%,100%{background:rgba(95,227,155,.3)}}
@keyframes svc-dot{0%,58%{background:var(--ok);box-shadow:0 0 12px rgba(95,227,155,.9)}64%,92%{background:var(--dim);box-shadow:none}98%,100%{background:var(--ok);box-shadow:0 0 12px rgba(95,227,155,.9)}}
@keyframes svc-on{0%,58%{opacity:1}62%,94%{opacity:0}98%,100%{opacity:1}}
@keyframes svc-off{0%,58%{opacity:0}62%,94%{opacity:1}98%,100%{opacity:0}}
.services__chips{padding:14px}
.services__side{display:grid;gap:18px}
.services__note{color:var(--muted);font-size:.95rem}

/* ----- Cache and performance ----- */
.downloads__count{color:var(--amber);font-weight:700}
.bars{display:grid;gap:14px;padding:18px 14px 6px}
.bar{display:grid;grid-template-columns:64px 1fr 22px;align-items:center;gap:10px}
.bar code{color:var(--text);font-size:12.5px;overflow:hidden;text-overflow:ellipsis}
.bar__track{height:8px;border-radius:8px;background:var(--line);overflow:hidden}
.bar__fill{display:block;height:100%;border-radius:8px;background:var(--grad);transform:scaleX(0);transform-origin:left;animation:bar 5s var(--ease) calc(var(--i) * .18s) infinite}
.bar:nth-child(2) .bar__fill{animation-timing-function:cubic-bezier(.5,0,.2,1)}
.bar:nth-child(3) .bar__fill{animation-name:bar-cached;background:var(--ok)}
.bar:nth-child(4) .bar__fill{animation-timing-function:cubic-bezier(.7,0,.3,1)}
.bar__done{color:var(--ok);opacity:0;animation:bar-done 5s linear calc(var(--i) * .18s) infinite}
.bar:nth-child(3) .bar__done{animation-name:bar-done-cached}
.bar__done .icon{width:16px;height:16px;stroke-width:2.8}
@keyframes bar{0%{transform:scaleX(0)}62%,92%{transform:scaleX(1)}100%{transform:scaleX(0)}}
@keyframes bar-cached{0%{transform:scaleX(0)}8%,92%{transform:scaleX(1)}100%{transform:scaleX(0)}}
@keyframes bar-done{0%,60%{opacity:0;transform:scale(.4)}66%,92%{opacity:1;transform:scale(1)}100%{opacity:0}}
@keyframes bar-done-cached{0%,8%{opacity:0;transform:scale(.4)}14%,92%{opacity:1;transform:scale(1)}100%{opacity:0}}
.cachebox{display:flex;align-items:center;gap:8px;margin:14px;padding:11px 12px;border:1px dashed var(--line-2);border-radius:var(--r-sm);color:var(--muted);font-family:var(--mono);font-size:12px}
.cachebox .icon{color:var(--amber)}
.cachebox span{margin-right:auto}
.cachebox i{width:12px;height:12px;border-radius:3px;background:var(--line-2);animation:cache 5s ease-in-out calc(var(--i) * .3s) infinite}
@keyframes cache{0%,20%{background:var(--line-2);transform:scale(1)}30%{background:var(--amber);transform:scale(1.3)}40%,100%{background:rgba(255,178,63,.45);transform:scale(1)}}

/* ----- Reproducible environments ----- */
.transfer{display:grid;grid-template-columns:minmax(0,1fr) minmax(48px,.8fr) minmax(0,1fr);align-items:center;gap:8px;max-width:620px;margin:0 auto 28px}
.machine{display:grid;justify-items:center}
.machine__screen{display:grid;grid-template-columns:repeat(3,1fr);gap:6px;width:100%;max-width:170px;aspect-ratio:1.45;padding:12px;border:2px solid var(--line-2);border-radius:12px 12px 4px 4px;background:var(--bg-2)}
.machine__screen i{border-radius:5px;background:var(--grad);animation:glow 3s ease-in-out calc(var(--i) * .3s) infinite}
.machine--to .machine__screen i{opacity:0;animation:land 6s var(--spring) calc(1.2s + var(--i) * .55s) infinite}
.machine__base{width:118%;max-width:200px;height:8px;border-radius:2px 2px 10px 10px;background:var(--line-2)}
@keyframes land{0%,4%{opacity:0;transform:scale(0)}12%,82%{opacity:1;transform:scale(1)}92%,100%{opacity:0;transform:scale(0)}}
.transfer__wire{position:relative;height:44px}
.transfer__wire::before{content:"";position:absolute;left:0;right:0;top:50%;border-top:2px dashed var(--line-2)}
.transfer__packet{position:absolute;top:50%;left:0;width:9px;height:9px;margin:-4.5px 0 0 -4.5px;border-radius:3px;background:var(--amber);box-shadow:0 0 12px rgba(255,138,31,.9);animation:packet 2.4s linear calc(var(--i) * .6s) infinite}
@keyframes packet{0%{left:0;opacity:0}12%{opacity:1}88%{opacity:1}100%{left:100%;opacity:0}}
.transfer__file{position:absolute;left:50%;top:50%;display:grid;place-items:center;width:34px;height:34px;translate:-50% -50%;border:1px solid rgba(255,178,63,.5);border-radius:10px;background:var(--panel-2);color:var(--amber);animation:float 3s ease-in-out infinite}
.transfer__file .icon{width:18px;height:18px}
.step{display:grid;align-content:start;justify-items:start;gap:4px}
.step__icon{display:grid;place-items:center;width:42px;height:42px;margin-bottom:8px;border-radius:12px;background:rgba(255,178,63,.1);color:var(--amber)}
.step__cmd{margin-top:12px;padding:7px 11px;border:1px solid var(--line-2);border-radius:9px;background:var(--bg);color:var(--gold);font-size:12.5px;overflow-wrap:anywhere}

/* ----- Architecture ----- */
.modules{display:grid;grid-template-columns:1fr 1fr;gap:10px}
.module{position:relative;display:grid;align-content:start;gap:3px;padding:16px 14px;border:1px solid var(--line);border-radius:var(--r-sm);background:linear-gradient(180deg,var(--panel-2),var(--panel));overflow:hidden}
.module__num{color:var(--amber);font-family:var(--mono);font-size:11px;font-weight:600}
.module h3{font-size:1rem;line-height:1.25;font-family:var(--mono);letter-spacing:-.01em;overflow-wrap:anywhere}
.module p{color:var(--muted);font-size:12.5px;line-height:1.4}
.module__pulse{position:absolute;inset:0;border-radius:inherit;border:1px solid var(--amber);opacity:0;pointer-events:none;box-shadow:inset 0 0 24px rgba(255,138,31,.25);animation:module 7s ease-in-out calc(var(--i) * .5s) infinite}
@keyframes module{0%{opacity:0}4%{opacity:1}12%,100%{opacity:0}}
.module:nth-child(2){background:linear-gradient(160deg,rgba(255,106,31,.22),var(--panel))}

/* ----- Ecosystem ----- */
.products{position:relative;display:grid;gap:12px;padding-left:22px}
.products::before{content:"";position:absolute;left:5px;top:10px;bottom:10px;width:2px;border-radius:2px;background:linear-gradient(var(--amber),var(--ember),transparent)}
.product{position:relative;display:flex;gap:14px;align-items:center;padding:16px;border:1px solid var(--line);border-radius:var(--r);background:linear-gradient(180deg,var(--panel-2),var(--panel))}
.product::before{content:"";position:absolute;left:-22px;top:50%;width:12px;height:12px;margin-top:-6px;border-radius:50%;background:var(--bg);border:2px solid var(--amber);animation:beacon 4.9s ease-in-out calc(var(--i) * .7s) infinite}
@keyframes beacon{0%,100%{box-shadow:0 0 0 0 rgba(255,178,63,0);background:var(--bg)}10%{box-shadow:0 0 0 7px rgba(255,178,63,.2);background:var(--amber)}24%{box-shadow:0 0 0 0 rgba(255,178,63,0);background:var(--bg)}}
.product__icon{display:grid;place-items:center;flex:none;width:44px;height:44px;border-radius:13px;background:var(--grad);color:#1a0c04}
.product__icon .icon{width:22px;height:22px;stroke-width:2.1}
.product h3{font-size:1.06rem;line-height:1.25}
.product__brand{color:var(--amber);font-weight:900;letter-spacing:.08em}
.product p{color:var(--muted);font-size:.93rem;line-height:1.45}

/* ----- Platforms ----- */
.platform__icon{display:grid;place-items:center;width:48px;height:48px;margin-bottom:14px;border-radius:14px;background:rgba(255,178,63,.1);color:var(--amber)}
.platform__icon .icon{width:24px;height:24px}
.platform h3{font-size:1.4rem}
.platform__stage{display:inline-block;margin-top:8px!important;padding:3px 10px;border-radius:999px;background:rgba(95,227,155,.1);border:1px solid rgba(95,227,155,.4);color:var(--ok)!important;font-size:12px!important;font-weight:700}
.platform--later{border-style:dashed}
.platform--later .platform__stage{background:rgba(255,232,208,.05);border-color:var(--line-2);color:var(--muted)!important}
.platform--later .platform__icon{color:var(--dim);background:rgba(255,232,208,.05)}

/* ----- Call to action ----- */
.call{position:relative;padding-block:96px;text-align:center;overflow:hidden;border-top:1px solid var(--line);background:radial-gradient(ellipse 120% 80% at 50% 110%,rgba(255,106,31,.35),rgba(224,58,26,.08) 45%,transparent 70%)}
.call__canvas{position:absolute;inset:0;width:100%;height:100%;pointer-events:none}
.call__wrap{position:relative;display:grid;justify-items:center;gap:16px}
.call__brand{font-family:var(--mono);font-size:13px;font-weight:700;letter-spacing:.4em;padding-left:.4em;color:var(--amber)}
.call__title{font-size:clamp(2.2rem,11vw,5rem);font-weight:900;line-height:1;letter-spacing:-.04em;background:linear-gradient(180deg,#fff 30%,#ffb23f 75%,#ff6a1f);-webkit-background-clip:text;background-clip:text;color:transparent;text-wrap:balance}
.call__text{max-width:600px;color:var(--muted);font-size:clamp(1rem,4vw,1.15rem);text-wrap:pretty}
.call__actions{display:grid;gap:10px;width:100%;max-width:420px;margin-top:10px}

@media (min-width:560px){
.feature{display:block;padding:24px}
.feature__top{display:flex;align-items:center;justify-content:space-between;margin-bottom:14px}
.feature h3{padding-right:0}
.feature__num{position:static}
.grid--features,.pillars,.grid--sources{grid-template-columns:1fr 1fr}
.modules{grid-template-columns:repeat(3,1fr)}
.stats{grid-template-columns:repeat(3,1fr)}
.stat:last-child{grid-column:auto}
.stat:nth-child(4),.stat:nth-child(5){grid-column:span 1}
.pipe{padding:28px 14px 22px}
.pipe__label{font-size:13.5px}
.code__body{font-size:13px;padding:18px}
.call__actions{display:flex;flex-wrap:wrap;justify-content:center;max-width:none}
.demo__side .btn{width:auto}
}
@media (min-width:760px){
.grid--three{grid-template-columns:repeat(3,1fr)}
.products{grid-template-columns:1fr 1fr;padding-left:0}
.products::before,.product::before{display:none}
.explorer{grid-template-columns:minmax(0,.8fr) minmax(0,1.2fr);gap:32px;align-items:start}
.stats{grid-template-columns:repeat(5,1fr)}
.pipe__node{width:54px;height:54px;font-size:16px}
.pipe__link{top:26px;left:calc(50% + 34px);width:calc(100% - 68px)}
}
@media (min-width:900px){
.grid--features{grid-template-columns:repeat(3,1fr)}
.pillars{grid-template-columns:repeat(4,1fr)}
.grid--sources{grid-template-columns:repeat(5,1fr)}
.source{flex-direction:column}
.modules{grid-template-columns:repeat(4,1fr)}
.duo--code{grid-template-columns:1.1fr .9fr;align-items:start}
.orbit{--r:150px;width:400px}
.call{padding-block:150px}
}
@media (min-width:1100px){
.modules{grid-template-columns:repeat(7,1fr)}
.products{grid-template-columns:repeat(4,1fr)}
}

/* ----- Get FERRO, limits, roadmap ----- */
.getferro{display:grid;gap:12px;margin-top:28px;min-width:0}
.getferro h3{font-size:1.2rem}
.limits{display:grid;gap:12px;margin-top:28px;padding:18px 16px;border:1px solid rgba(255,178,63,.28);border-radius:var(--r);background:rgba(255,178,63,.05);min-width:0}
.limits h3{font-size:1.15rem}
.limits__list{display:grid;gap:10px;margin:0;padding:0;list-style:none}
.limits__list li{display:grid;grid-template-columns:auto minmax(0,1fr);gap:10px;align-items:start;color:var(--muted);font-size:.95rem}
.limits__list .icon{width:18px;height:18px;margin-top:2px;color:var(--amber)}
.roadmap{display:grid;gap:14px;margin:8px 0 28px;min-width:0}
.roadmap h3{font-size:1.2rem}
.roadmap__list{display:grid;grid-template-columns:minmax(0,1fr);gap:10px;margin:0;padding:0;list-style:none}
.roadmap__item{display:grid;align-content:start;gap:6px;padding:14px 16px;border:1px solid var(--line);border-radius:var(--r);background:var(--bg-2);color:var(--muted);font-size:.95rem;min-width:0}
.roadmap__head{display:flex;flex-wrap:wrap;align-items:center;gap:6px 10px}
.roadmap__phase{color:var(--text);font-weight:800}
.roadmap__state{padding:2px 10px;border:1px solid var(--line-2);border-radius:999px;font-family:var(--mono);font-size:12px}
.roadmap__item.is-done .roadmap__state{border-color:transparent;background:var(--grad);color:#1a0c04}
.roadmap__item.is-now{border-color:var(--amber)}
.roadmap__item.is-now .roadmap__state{border-color:var(--amber);color:var(--amber)}
@media (min-width:768px){.roadmap__list{grid-template-columns:repeat(2,minmax(0,1fr))}}
@media (min-width:1100px){.roadmap__list{grid-template-columns:repeat(5,minmax(0,1fr))}}

/* ----- History ----- */
.timeline{display:grid;gap:0;margin:0;padding:0 0 0 18px;list-style:none;border-left:2px solid var(--line-2);min-width:0}
.timeline__item{position:relative;display:grid;gap:2px;align-content:start;padding:10px 0 14px 16px;color:var(--muted);font-size:.95rem;min-width:0}
.timeline__item::before{content:"";position:absolute;left:-25px;top:16px;width:12px;height:12px;border-radius:50%;background:var(--grad);box-shadow:0 0 0 4px var(--bg)}
.timeline__version{color:var(--amber);font-family:var(--mono);font-weight:700}
@media (min-width:900px){.timeline{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));column-gap:32px}}

/* ----- Questions ----- */
.faq__list{display:grid;gap:10px;min-width:0}
.faq__item{border:1px solid var(--line);border-radius:var(--r);background:var(--bg-2);overflow:hidden}
.faq__item[open]{border-color:var(--amber)}
.faq__question{display:flex;justify-content:space-between;gap:12px;padding:16px;font-weight:700;cursor:pointer;list-style:none;min-height:48px;align-items:center}
.faq__question::-webkit-details-marker{display:none}
.faq__question::after{content:"+";flex:none;color:var(--amber);font-family:var(--mono);font-size:1.3rem;line-height:1;transition:transform .3s var(--spring)}
.faq__item[open] .faq__question::after{transform:rotate(45deg)}
.faq__answer{padding:0 16px 16px;color:var(--muted);overflow-wrap:anywhere}
/* ----- Installing FERRO: commands to copy, its page ----- */
.copycmd{display:flex;align-items:center;gap:10px;min-width:0;padding:8px 8px 8px 14px;border:1px solid rgba(255,178,63,.35);border-radius:var(--r-sm);background:var(--bg-2);font-family:var(--mono);font-size:12.5px;line-height:1.5}
.copycmd__prompt{flex:none;color:var(--amber)}
.copycmd__code{flex:1;min-width:0;color:var(--gold);overflow-wrap:anywhere;user-select:all;-webkit-user-select:all}
.w{white-space:nowrap}
.copycmd__btn{flex:none;display:inline-flex;align-items:center;gap:6px;min-height:40px;padding:8px 12px;border:1px solid var(--line-2);border-radius:999px;color:var(--text);font-family:var(--sans,inherit);font-size:13px;font-weight:700;background:rgba(255,232,208,.05);transition:background .25s,border-color .25s,color .25s}
.copycmd__btn .icon{width:15px;height:15px}
.copycmd__btn.is-copied{background:var(--grad);border-color:transparent;color:#1a0c04}
@media (hover:hover){.copycmd__btn:hover{border-color:var(--amber)}}
@media (max-width:420px){.copycmd__label{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0)}}
.hero__get{display:grid;gap:8px;max-width:560px;margin-top:18px;opacity:0;animation:rise .8s var(--ease) calc(var(--t0) + 1.42s) forwards}
.getferro .copycmd+.copycmd{margin-top:-4px}
.getferro .btn{justify-self:start}
.getsteps{display:grid;gap:14px}
.getstep{display:grid;gap:10px;min-width:0}
.getstep h2{font-size:1.2rem;letter-spacing:-.01em}
.getstep p{color:var(--muted)}
.getstep__num{display:grid;place-items:center;width:34px;height:34px;border-radius:50%;background:var(--grad);color:#1a0c04;font-family:var(--mono);font-weight:800}
.ticks{display:grid;gap:10px}
.ticks li{display:flex;gap:10px;align-items:flex-start;color:var(--muted)}
.ticks .icon{flex:none;width:18px;height:18px;margin-top:3px;color:var(--amber)}
.doc__shot{display:block;width:100%;height:auto;margin:14px 0 4px;border:1px solid var(--line);border-radius:var(--r-sm)}
.getdl{display:grid;gap:10px;margin-top:6px}
.getdl__row{display:flex;flex-wrap:wrap;align-items:center;gap:10px 14px;padding:10px 12px;border:1px solid var(--line);border-radius:var(--r-sm);background:var(--bg-2)}
.getdl__name{flex:1 1 160px;font-weight:700}
.getdl__sum{color:var(--gold);font-family:var(--mono);font-size:12.5px;text-decoration:underline;text-underline-offset:3px}
.getpage .doc__part .copycmd{margin-top:4px}
.doc .getdl .btn{margin-top:0}
.doc .getdl a.btn .icon{transform:none}
/* ----- The usage guide ----- */
.guide__toc{display:grid;gap:10px}
.guide__toc h2{font-size:1.1rem}
.guide__toc ol{display:grid;gap:6px;padding-left:1.4em;list-style:decimal;color:var(--dim)}
.guide__toc a{color:var(--gold);text-decoration:underline;text-decoration-color:rgba(255,178,63,.35);text-underline-offset:3px}
.guide__part{display:grid;gap:10px;min-width:0;scroll-margin-top:calc(var(--nav) + 16px)}
.guide__part h2{font-size:1.25rem;letter-spacing:-.01em}
.guide__part p{color:var(--muted)}
.doc .guide__get{margin-top:16px}
.doc a.btn.guide__get .icon{transform:none}
@media (min-width:760px){.guide__toc ol{grid-template-columns:1fr 1fr;column-gap:28px}}
.pkg__fact{white-space:nowrap}
/* ----- Versions per directory ----- */
.versions__windows{display:grid;gap:14px;min-width:0}
.versions__body{padding:14px;font-family:var(--mono);font-size:12px;line-height:1.75;white-space:pre-wrap;overflow-wrap:anywhere}
.vline{display:block}
.js [data-reveal=lines] .vline{opacity:0;transform:translate3d(-8px,0,0);transition:opacity .45s var(--ease) var(--d),transform .45s var(--ease) var(--d)}
.js [data-reveal=lines].in .vline{opacity:1;transform:none}
.vline__dir{color:var(--steel)}
.vline__prompt{color:var(--fire);font-weight:700}
.vline__cmd{color:var(--text)}
.vline--ok{color:var(--text)}
.vline__tick{margin-right:.6em;color:var(--ok);font-weight:700}
.vline--out{color:var(--muted)}
.vline__version{padding:1px 6px;border-radius:6px;background:rgba(255,138,31,.14);color:var(--gold);font-weight:700}
.js [data-reveal=lines].in .vline__version{animation:glow 3s ease-in-out calc(var(--d) + .4s) 2}
.versions__file .code__body{padding-bottom:16px}
.versions__side{display:grid;gap:18px;align-content:start;min-width:0}
.versions__note{color:var(--muted);font-size:.95rem}
@media (min-width:900px){.versions__body{font-size:13px;padding:18px}}
"###;
