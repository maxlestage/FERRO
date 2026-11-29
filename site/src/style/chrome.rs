//! The navigation, the menu of small screens and the opening animation.

pub const CSS: &str = r###"
/* ----- Navigation ----- */
.nav{position:fixed;inset:0 0 auto 0;z-index:60;transition:transform .45s var(--ease),background .3s,border-color .3s;border-bottom:1px solid transparent}
.nav--solid{background:rgba(10,9,8,.78);backdrop-filter:blur(16px) saturate(1.3);-webkit-backdrop-filter:blur(16px) saturate(1.3);border-bottom-color:var(--line)}
.nav--hidden{transform:translateY(-100%)}
.menu-open .nav{transform:none;background:transparent;border-bottom-color:transparent;backdrop-filter:none;-webkit-backdrop-filter:none}
.nav__inner{display:flex;align-items:center;gap:10px;height:var(--nav);max-width:1180px;margin-inline:auto;padding-inline:var(--pad)}
.brand{display:inline-flex;align-items:center;gap:10px;margin-right:auto;font-weight:900;letter-spacing:.14em;font-size:17px}
.brand .mark{transition:transform .5s var(--spring)}
.brand__name{background:linear-gradient(180deg,#fff,#d9cdbf);-webkit-background-clip:text;background-clip:text;color:transparent}
@media (hover:hover){.brand:hover .mark{transform:rotate(-8deg) scale(1.08)}}
.nav__links{display:none}
.nav__link{position:relative;padding:8px 12px;border-radius:999px;color:var(--muted);font-size:14px;font-weight:600;transition:color .25s}
.nav__link::after{content:"";position:absolute;left:12px;right:12px;bottom:3px;height:2px;border-radius:2px;background:var(--grad);transform:scaleX(0);transform-origin:left;transition:transform .35s var(--ease)}
.nav__link.is-active{color:var(--text)}
.nav__link.is-active::after{transform:scaleX(1)}
@media (hover:hover){.nav__link:hover{color:var(--text)}.nav__link:hover::after{transform:scaleX(1)}}
.nav__link--demo{display:inline-flex;align-items:center;gap:6px;margin-left:6px;border:1px solid rgba(255,178,63,.45);color:var(--gold);background:rgba(255,178,63,.08)}
.nav__link--demo::after{display:none}
.nav__link--demo .icon{width:13px;height:13px;fill:currentColor;stroke-width:1.5}
.nav__link--demo.is-active{background:var(--grad);border-color:transparent;color:#1a0c04}
@media (hover:hover){.nav__link--demo:hover{background:rgba(255,178,63,.18);color:var(--gold)}}
.site--app .nav{background:rgba(10,9,8,.92);border-bottom-color:var(--line)}
.nav__github{display:none;place-items:center;width:42px;height:42px;border-radius:50%;border:1px solid var(--line-2);color:var(--muted);transition:color .25s,border-color .25s,transform .35s var(--spring)}
.nav__github .icon{width:20px;height:20px}
@media (hover:hover){.nav__github:hover{color:var(--text);border-color:var(--amber);transform:rotate(8deg)}}
.nav__install{min-height:40px;padding:8px 14px;font-size:13.5px;gap:7px;animation:none}
.nav__install .icon{width:16px;height:16px}
.nav__install::after{display:none}
.nav__install[aria-current="page"]{box-shadow:0 0 0 2px var(--gold)}
.menu__link--install{color:var(--gold)}
.nav__progress{position:absolute;left:0;right:0;bottom:-1px;height:2px;background:var(--grad);transform:scaleX(var(--scroll,0));transform-origin:left}

.lang{position:relative;display:inline-grid;grid-template-columns:repeat(3,38px);padding:3px;border:1px solid var(--line-2);border-radius:999px;background:rgba(255,232,208,.03)}
.lang__pill{position:absolute;top:3px;left:3px;width:38px;height:calc(100% - 6px);border-radius:999px;background:var(--grad);transform:translateX(calc(var(--idx) * 38px));transition:transform .4s var(--spring)}
.lang__btn{position:relative;display:grid;place-items:center;height:34px;color:var(--muted);font-family:var(--mono);font-size:11.5px;font-weight:700;letter-spacing:.06em;transition:color .25s}
.lang__btn.is-active{color:#1a0c04}
.lang--nav{display:none}
.lang--menu,.lang--footer{grid-template-columns:repeat(3,52px)}
.lang--menu .lang__pill,.lang--footer .lang__pill{width:52px;transform:translateX(calc(var(--idx) * 52px))}
.lang--menu .lang__btn,.lang--footer .lang__btn{height:42px;font-size:13px}

.burger{position:relative;display:grid;place-items:center;width:44px;height:44px;border:1px solid var(--line-2);border-radius:50%;background:rgba(255,232,208,.03)}
.burger span{position:absolute;width:18px;height:2px;border-radius:2px;background:var(--text);transition:transform .4s var(--spring),opacity .25s}
.burger span:nth-child(1){transform:translateY(-6px)}
.burger span:nth-child(3){transform:translateY(6px)}
.burger.is-open span:nth-child(1){transform:rotate(45deg)}
.burger.is-open span:nth-child(2){opacity:0;transform:scaleX(0)}
.burger.is-open span:nth-child(3){transform:rotate(-45deg)}

/* ----- Menu of small screens ----- */
.menu{position:fixed;inset:0;z-index:50;display:flex;flex-direction:column;justify-content:space-between;gap:24px;padding:calc(var(--nav) + 24px) var(--pad) calc(28px + env(safe-area-inset-bottom));background:rgba(10,9,8,.96);backdrop-filter:blur(18px);-webkit-backdrop-filter:blur(18px);overflow-y:auto;visibility:hidden;opacity:0;clip-path:circle(0% at calc(100% - 42px) 30px);transition:clip-path .6s var(--ease),opacity .3s,visibility 0s .6s}
.menu-open .menu{visibility:visible;opacity:1;clip-path:circle(150% at calc(100% - 42px) 30px);transition:clip-path .7s var(--ease),opacity .3s,visibility 0s}
.menu-open body{overflow:hidden}
.menu__glow{position:absolute;right:-30%;bottom:-20%;width:90%;aspect-ratio:1;border-radius:50%;background:radial-gradient(circle,rgba(255,106,31,.28),transparent 65%);pointer-events:none;animation:glow 5s ease-in-out infinite}
.menu nav{position:relative;display:grid}
.menu__link{display:flex;align-items:baseline;flex-direction:row-reverse;justify-content:flex-end;gap:14px;padding:13px 0;border-bottom:1px solid var(--line);font-size:clamp(1.5rem,7.5vw,2.1rem);font-weight:800;letter-spacing:-.02em;opacity:0;transform:translate3d(0,24px,0);transition:opacity .3s,transform .3s}
.menu-open .menu__link{opacity:1;transform:none;transition:opacity .6s var(--ease) calc(.15s + var(--i) * 55ms),transform .7s var(--ease) calc(.15s + var(--i) * 55ms)}
.menu__num{color:var(--amber);font-family:var(--mono);font-size:12px;font-weight:600;letter-spacing:.08em}
.menu__foot{position:relative;display:flex;align-items:center;justify-content:space-between;flex-wrap:wrap;gap:14px;color:var(--muted);font-size:14px}

/* ----- Opening animation ----- */
.loader{position:fixed;inset:0;z-index:100;display:grid;place-items:center;background:var(--bg);animation:loader-out .7s var(--ease) 1.5s forwards}
.intro-seen .loader{display:none}
.intro-seen .site--intro{--t0:0s}
.site--intro{--t0:1.5s}
.loader__inner{display:grid;justify-items:center;gap:18px}
.loader__stage{position:relative;display:grid;place-items:center;width:132px;height:132px}
.loader__stage .mark{width:84px;height:84px;border-radius:21px;animation:strike .9s var(--spring) both}
.loader__ring{position:absolute;inset:0;border-radius:50%;border:2px solid rgba(255,178,63,.5);opacity:0;animation:shock .9s var(--ease) .32s both}
.loader__spark{position:absolute;left:50%;top:50%;width:5px;height:5px;margin:-2.5px;border-radius:50%;background:var(--amber);box-shadow:0 0 10px 2px rgba(255,138,31,.9);opacity:0;transform:rotate(calc(var(--n) * 36deg)) translateY(-30px);animation:burst .8s var(--ease) calc(.3s + var(--n) * 12ms) both}
.loader__word{display:flex;gap:.22em;font-size:26px;font-weight:900;letter-spacing:.2em;padding-left:.2em}
.loader__word span{display:inline-block;opacity:0;transform:translateY(16px);animation:rise .5s var(--ease) calc(.45s + var(--i) * 70ms) forwards}
.loader__bar{width:150px;height:3px;border-radius:3px;background:var(--line-2);overflow:hidden}
.loader__bar span{display:block;height:100%;background:var(--grad);transform:scaleX(0);transform-origin:left;animation:load 1.15s var(--ease) .25s forwards}
.loader__label{color:var(--dim);font-family:var(--mono);font-size:11.5px;letter-spacing:.12em;text-transform:uppercase}
.loader__curtain{position:absolute;inset:auto 0 0 0;height:3px;background:var(--grad);transform:scaleX(0);transform-origin:left;animation:load 1.3s var(--ease) .15s forwards}
@keyframes strike{0%{opacity:0;transform:scale(2.2) rotate(-14deg)}45%{opacity:1;transform:scale(.9) rotate(0)}70%{transform:scale(1.06)}100%{transform:scale(1)}}
@keyframes shock{0%{opacity:.9;transform:scale(.5)}100%{opacity:0;transform:scale(1.9)}}
@keyframes burst{0%{opacity:1;transform:rotate(calc(var(--n) * 36deg)) translateY(-30px) scale(1)}100%{opacity:0;transform:rotate(calc(var(--n) * 36deg)) translateY(-96px) scale(.2)}}
@keyframes load{to{transform:scaleX(1)}}
@keyframes loader-out{0%{opacity:1;visibility:visible}100%{opacity:0;visibility:hidden;transform:translate3d(0,-4%,0)}}

@media (min-width:480px){.lang--nav{display:inline-grid}}
@media (min-width:640px){.nav__github{display:grid}}
@media (min-width:1100px){
.nav__links{display:flex;align-items:center;gap:2px;margin-right:12px}
.burger{display:none}
.menu{display:none}
}
@media (prefers-reduced-motion:reduce){.loader{display:none}.site--intro{--t0:0s}}
"###;
