//! The hero, its terminal and the two bands under it.

pub const CSS: &str = r###"
.hero{position:relative;display:flex;flex-direction:column;min-height:100svh;padding-top:calc(var(--nav) + 20px);overflow:hidden}
.hero__canvas{position:absolute;inset:0;width:100%;height:100%;pointer-events:none;opacity:0;animation:fade 1.4s ease calc(var(--t0) + .2s) forwards}
.hero__grid{position:absolute;inset:0;pointer-events:none;background-image:linear-gradient(var(--line) 1px,transparent 1px),linear-gradient(90deg,var(--line) 1px,transparent 1px);background-size:44px 44px;-webkit-mask-image:radial-gradient(ellipse 90% 70% at 50% 30%,#000 10%,transparent 75%);mask-image:radial-gradient(ellipse 90% 70% at 50% 30%,#000 10%,transparent 75%);translate:0 calc(var(--hs,0) * 90px);animation:grid 14s linear infinite}
.hero__glow{position:absolute;left:50%;bottom:-34%;width:140%;aspect-ratio:1.6;transform:translateX(-50%);border-radius:50%;pointer-events:none;background:radial-gradient(ellipse at center,rgba(255,106,31,.42),rgba(224,58,26,.14) 42%,transparent 68%);animation:breathe 7s ease-in-out infinite}
@keyframes grid{to{background-position:0 44px,44px 0}}
@keyframes breathe{0%,100%{opacity:.7;transform:translateX(-50%) scale(1)}50%{opacity:1;transform:translateX(-50%) scale(1.08)}}
.hero__wrap{position:relative;display:grid;gap:36px;flex:1;align-content:center;padding-block:20px 56px}
.hero__copy{display:grid;justify-items:start}
.hero__status{opacity:0;animation:rise .7s var(--ease) calc(var(--t0) + .1s) forwards}
.hero__eyebrow{margin-top:16px;color:var(--amber);font-family:var(--mono);font-size:12px;font-weight:600;letter-spacing:.12em;text-transform:uppercase;opacity:0;animation:rise .7s var(--ease) calc(var(--t0) + .18s) forwards}
.hero__title{width:min(100%,560px);margin-top:14px;line-height:0;filter:drop-shadow(0 12px 40px rgba(255,106,31,.45))}
.hero__title .wm__l{stroke-dasharray:1;stroke-dashoffset:1;animation:draw 1.5s var(--ease) calc(var(--t0) + .25s + var(--i) * .13s) forwards,undash 1ms linear calc(var(--t0) + 2.5s) forwards}
@keyframes undash{to{stroke-dasharray:none}}
.hero__title .wm{animation:heat 5s ease-in-out calc(var(--t0) + 2s) infinite}
@keyframes heat{0%,100%{filter:brightness(1)}50%{filter:brightness(1.25) saturate(1.15)}}
.hero__tagline{margin-top:20px;font-size:clamp(1.7rem,8.4vw,3.3rem);font-weight:800;line-height:1.05;letter-spacing:-.035em}
.split .word{display:inline-block;white-space:nowrap}
.split .ch{display:inline-block;opacity:0;transform:translate3d(0,.55em,0) rotate(8deg);animation:ch .75s var(--spring) calc(var(--t0) + .7s + var(--i) * 26ms) forwards}
@keyframes ch{to{opacity:1;transform:none}}
.hero__motto{display:flex;flex-wrap:wrap;gap:4px 10px;margin-top:14px;font-family:var(--mono);font-size:13px;font-weight:600;letter-spacing:.04em}
.hero__motto span{opacity:0;background:var(--grad);-webkit-background-clip:text;background-clip:text;color:transparent;animation:rise .6s var(--ease) calc(var(--t0) + 1.25s + var(--i) * .14s) forwards}
.hero__lead{margin-top:16px;max-width:560px;color:var(--muted);font-size:clamp(1rem,4.1vw,1.16rem);opacity:0;animation:rise .8s var(--ease) calc(var(--t0) + 1.35s) forwards;text-wrap:pretty}
.hero__actions{display:grid;gap:10px;width:100%;margin-top:24px;opacity:0;animation:rise .8s var(--ease) calc(var(--t0) + 1.5s) forwards}
.hero__chips{margin-top:20px;opacity:0;animation:rise .8s var(--ease) calc(var(--t0) + 1.65s) forwards}
.hero__demo{position:relative;display:grid;gap:10px;opacity:0;animation:rise 1s var(--ease) calc(var(--t0) + 1.1s) forwards;transform-style:preserve-3d}
.hero__demo .window{transform:perspective(900px) rotateX(var(--rx,0deg)) rotateY(var(--ry,0deg));transition:transform .5s var(--ease)}
.hero__halo{position:absolute;inset:-8% -4%;z-index:-1;border-radius:40px;background:conic-gradient(from 0deg,rgba(255,178,63,.5),rgba(224,58,26,.1),rgba(255,106,31,.5),rgba(255,178,63,.08),rgba(255,178,63,.5));filter:blur(38px);opacity:.5;animation:spin 14s linear infinite}
.hero__scroll{position:absolute;left:50%;bottom:14px;display:none;flex-direction:column;align-items:center;gap:8px;transform:translateX(-50%);color:var(--dim);font-family:var(--mono);font-size:10.5px;letter-spacing:.18em;text-transform:uppercase}
.hero__scroll i{width:1px;height:34px;background:linear-gradient(var(--amber),transparent);transform-origin:top;animation:drip 2s var(--ease) infinite}
@keyframes drip{0%{transform:scaleY(0);opacity:1}60%{transform:scaleY(1);opacity:1}100%{transform:scaleY(1);opacity:0}}

/* ----- Terminal ----- */
.term__body{min-height:calc(12 * 1.75em + 28px);padding:14px;font-family:var(--mono);font-size:12.5px;line-height:1.75}
.term__line{white-space:pre-wrap;overflow-wrap:anywhere;animation:line .35s var(--ease) both}
@keyframes line{from{opacity:0;transform:translate3d(-6px,0,0)}to{opacity:1;transform:none}}
.term__line--cmd{animation:none}
.term__prompt{margin-right:9px;color:var(--fire);font-weight:700}
.term__cmd{color:var(--text)}
.caret{display:inline-block;width:8px;height:1.1em;margin-left:2px;vertical-align:text-bottom;background:var(--amber);animation:blink 1s steps(1) infinite}
.term__line--brand{margin-top:4px;color:var(--fire);font-weight:900;letter-spacing:.22em}
.term__line--step{display:flex;gap:9px;align-items:center;color:var(--muted)}
.term__spin{flex:none;width:9px;height:9px;border-radius:50%;background:var(--dim)}
.term__line--step.is-busy{color:var(--gold)}
.term__line--step.is-busy .term__spin{background:none;border:2px solid var(--amber);border-right-color:transparent;animation:spin .6s linear infinite}
.term__line--ok{color:var(--text)}
.term__tick{margin-right:9px;color:var(--ok);font-weight:700}
.term__line--dim{color:var(--dim)}
.term__line--sum{margin-top:4px;color:var(--gold);font-weight:700}
.term__replay{flex:none;padding:5px 12px;border:1px solid var(--line-2);border-radius:999px;color:var(--muted);font-size:11.5px;font-weight:600;opacity:0;pointer-events:none;transition:opacity .3s,color .2s,border-color .2s}
.term__replay.is-visible{opacity:1;pointer-events:auto}
@media (hover:hover){.term__replay:hover{color:var(--text);border-color:var(--amber)}}

/* ----- The two bands ----- */
.marquee{position:relative;display:grid;gap:10px;padding-block:18px;border-block:1px solid var(--line);background:var(--bg-2);overflow:hidden}
.marquee::before,.marquee::after{content:"";position:absolute;top:0;bottom:0;z-index:1;width:14%;pointer-events:none}
.marquee::before{left:0;background:linear-gradient(90deg,var(--bg-2),transparent)}
.marquee::after{right:0;background:linear-gradient(270deg,var(--bg-2),transparent)}
.marquee__band{overflow:hidden}
.marquee__track{display:flex;width:max-content;animation:marquee 46s linear infinite}
.marquee__band--reverse .marquee__track{animation-direction:reverse;animation-duration:58s}
.marquee__group{display:flex;flex:none}
.marquee__group li{display:flex;align-items:center;gap:14px;padding-right:14px;color:var(--muted);font-size:14px;font-weight:600;white-space:nowrap}
.marquee__band--code li{color:var(--gold);font-family:var(--mono);font-size:13px;font-weight:500}
.marquee__dot{width:6px;height:6px;border-radius:2px;background:var(--grad);transform:rotate(45deg)}
@keyframes marquee{to{transform:translate3d(-50%,0,0)}}

@media (min-width:480px){.hero__actions{display:flex;flex-wrap:wrap;width:auto}}
@media (min-width:640px){
.term__body{font-size:13.5px;padding:18px}
.hero__title{width:min(100%,640px)}
}
@media (min-width:900px){
.hero__wrap{grid-template-columns:1.05fr .95fr;gap:48px;align-items:center;padding-block:28px 84px}
.hero__scroll{display:flex}
}
"###;
