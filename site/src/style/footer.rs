//! The footer, the legal page and the "not found" page.

pub const CSS: &str = r###"
.footer{position:relative;padding-top:64px;border-top:1px solid var(--line);background:var(--bg-2);overflow:hidden}
.footer__glow{position:absolute;left:50%;top:-180px;width:min(900px,160%);height:360px;translate:-50% 0;border-radius:50%;background:radial-gradient(ellipse,rgba(255,106,31,.2),transparent 65%);pointer-events:none}
.footer .wrap{position:relative}
.footer__top{display:grid;gap:36px;padding-bottom:36px;border-bottom:1px solid var(--line)}
.footer__brand{display:grid;justify-items:start;gap:12px}
.footer__brand .brand{font-size:20px}
.footer__brand .mark{width:42px;height:42px;border-radius:11px}
.footer__tagline{font-size:clamp(1.5rem,6.6vw,2.1rem);font-weight:800;line-height:1.1;letter-spacing:-.03em;background:var(--grad);-webkit-background-clip:text;background-clip:text;color:transparent}
.footer__about{max-width:440px;color:var(--muted);font-size:.95rem}
.footer__title{margin-bottom:14px;color:var(--dim);font-family:var(--mono);font-size:11.5px;font-weight:600;letter-spacing:.14em;text-transform:uppercase}
.footer__app{display:grid;justify-items:start;align-content:start}
.footer__notes{display:grid;gap:10px;margin-bottom:26px}
.footer__notes li{display:flex;gap:10px;color:var(--muted);font-size:.93rem;line-height:1.45}
.footer__notes .icon{margin-top:2px;color:var(--amber)}
.footer__cols{display:grid;grid-template-columns:1fr 1fr;gap:34px 20px;padding-block:36px}
.footer__col ul{display:grid;gap:4px}
.footer__col a,.footer__plain{display:inline-block;padding-block:8px;color:var(--muted);font-size:.95rem;line-height:1.3;transition:color .2s,transform .3s var(--ease)}
.footer__col a .icon{display:inline-block;width:13px;height:13px;margin-left:6px;vertical-align:-1px;opacity:.6}
.footer__plain{color:var(--dim)}
@media (hover:hover){.footer__col a:hover{color:var(--gold);transform:translateX(4px)}}
.footer__commands{padding-block:8px 28px}
.footer__cmds{display:flex;flex-wrap:wrap;gap:7px}
.footer__cmds a{display:inline-flex;align-items:center;min-height:34px;padding:5px 11px;border:1px solid var(--line);border-radius:9px;background:var(--bg);transition:border-color .2s,transform .3s var(--spring)}
.footer__cmds code{color:var(--muted);font-size:12px;transition:color .2s}
@media (hover:hover){.footer__cmds a:hover{border-color:var(--amber);transform:translateY(-2px)}.footer__cmds a:hover code{color:var(--gold)}}
.footer__built{padding-block:18px;border-top:1px solid var(--line);color:var(--dim);font-size:.9rem}
.footer__word{padding:26px var(--pad) 8px;opacity:.9}
.footer__word .wm{max-width:1180px;margin-inline:auto;filter:drop-shadow(0 0 30px rgba(255,106,31,.25))}
.footer__word .wm g{stroke-width:2.2}
.js [data-reveal=draw] .wm__l{stroke-dasharray:1;stroke-dashoffset:1;transition:stroke-dashoffset 2s var(--ease) calc(var(--i) * .16s)}
.js [data-reveal=draw].in .wm__l{stroke-dashoffset:0}
.footer__bottom{position:relative;display:grid;gap:10px;padding:20px 64px calc(26px + env(safe-area-inset-bottom)) 0;color:var(--dim);font-size:.86rem;line-height:1.5}
.footer__copy a{color:var(--muted);text-decoration:underline;text-decoration-color:var(--line-2);text-underline-offset:3px}
.footer__made{display:inline-flex;align-items:center;gap:8px;color:var(--amber);font-family:var(--mono);font-size:12px;font-weight:600;letter-spacing:.06em}
.footer__made .icon{animation:hammer 1.6s var(--ease) infinite;transform-origin:20% 80%}
@keyframes hammer{0%,100%{transform:rotate(0)}30%{transform:rotate(-28deg)}45%{transform:rotate(8deg)}60%{transform:rotate(0)}}
.totop{position:absolute;right:0;top:16px;display:grid;place-items:center;width:48px;height:48px;border:1px solid var(--line-2);border-radius:50%;color:var(--text);background:var(--panel-2);transition:transform .4s var(--spring),border-color .2s,background .3s}
.totop .icon{animation:float 2.4s ease-in-out infinite}
@media (hover:hover){.totop:hover{transform:translateY(-4px);border-color:var(--amber);background:var(--fire);color:#1a0c04}}

/* ----- Interactive demo page: an application under the navigation ----- */
.play{position:fixed;inset:var(--nav) 0 0 0;background:var(--bg)}
.play__stage{position:relative;width:100%;height:100%;max-width:1040px;margin-inline:auto;overflow:hidden}
.play__canvas{position:absolute;inset:0;width:100%;height:100%;max-width:none;opacity:0;transition:opacity .6s var(--ease);touch-action:none}
.play__stage.is-ready .play__canvas{opacity:1}
.play__stage.is-failed .play__canvas{display:none}
.play__intro{position:absolute;inset:0;display:grid;place-content:center;justify-items:center;gap:14px;padding:24px var(--pad);text-align:center;overflow-y:auto}
.play__stage.is-ready .play__intro{visibility:hidden}
.play__ring{width:54px;height:54px;border-radius:50%;border:3px solid var(--line-2);border-top-color:var(--fire);border-right-color:var(--amber);animation:spin .9s linear infinite}
.play__stage.is-failed .play__ring{display:none}
.play__title{font-size:clamp(1.5rem,6.6vw,2.4rem);font-weight:800;line-height:1.1;letter-spacing:-.03em;text-wrap:balance}
.play__lead{max-width:520px;color:var(--muted)}
.play__loading{color:var(--amber);font-family:var(--mono);font-size:12.5px;letter-spacing:.08em;animation:glow 1.6s ease-in-out infinite}
.play__failed{display:none;max-width:480px;padding:12px 14px;border:1px solid rgba(255,178,63,.4);border-radius:var(--r-sm);background:rgba(255,178,63,.08);color:var(--gold);font-size:.95rem}
.play__stage.is-failed .play__failed{display:block}
.play__stage.is-failed .play__loading{display:none}
.play .btn .icon{transform:rotate(180deg)}
@media (min-width:1040px){
.play{padding:18px 0 22px}
.play__stage{border:1px solid var(--line-2);border-radius:20px;box-shadow:0 30px 90px -30px rgba(255,106,31,.35)}
}

/* ----- Legal page ----- */
.doc{padding-block:calc(var(--nav) + 48px) 72px}
.doc .wrap{display:grid;gap:14px}
.doc .head{margin-bottom:14px}
.doc__part{display:grid;gap:6px}
.doc__part h2{font-size:1.2rem;letter-spacing:-.01em}
.doc__num{color:var(--amber);font-family:var(--mono);font-size:12px;font-weight:600}
.doc .btn{justify-self:start;margin-top:14px}
.doc .btn .icon{transform:rotate(180deg)}

/* ----- Not found ----- */
.lost{display:grid;align-items:center;min-height:100svh;padding-block:calc(var(--nav) + 40px) 64px;text-align:center;background:radial-gradient(ellipse 110% 70% at 50% 100%,rgba(255,106,31,.25),transparent 70%)}
.lost .wrap{display:grid;justify-items:center;gap:14px}
.lost__code{display:flex;gap:.04em;font-size:clamp(6rem,36vw,13rem);font-weight:900;line-height:.9;letter-spacing:-.05em;background:var(--grad);-webkit-background-clip:text;background-clip:text;color:transparent}
.lost__code span{display:inline-block;animation:float 4s ease-in-out infinite}
.lost__code span:nth-child(3){animation-delay:-2s}
.lost__zero{animation:wobble 3s ease-in-out infinite!important}
@keyframes wobble{0%,100%{transform:rotate(-10deg)}50%{transform:rotate(10deg) scale(1.06)}}
.lost__brand{font-family:var(--mono);font-size:14px;font-weight:800;letter-spacing:.4em;padding-left:.4em;color:var(--amber)}
.lost__title{font-size:clamp(1.6rem,7vw,2.6rem);font-weight:800;line-height:1.1;letter-spacing:-.03em;text-wrap:balance}
.lost__text{max-width:480px;color:var(--muted)}
.lost__actions{display:grid;gap:10px;width:100%;max-width:340px;margin-top:10px}

@media (min-width:640px){
.footer__cols{grid-template-columns:repeat(3,1fr)}
.footer__bottom{grid-template-columns:1fr auto;align-items:center}
.footer__disclaimer{grid-column:1 / -1}
.lost__actions{display:flex;flex-wrap:wrap;justify-content:center;max-width:none}
}
@media (min-width:900px){
.footer__top{grid-template-columns:1.3fr 1fr;gap:64px}
.footer__cols{grid-template-columns:repeat(5,1fr)}
}
"###;
