//! Runs one plugin, see `lib.rs`. The script engine knows neither files nor network, and this process gives up what rights it
//! has before it sees any code of a plugin.
#![windows_subsystem = "windows"]

use pounce_plugin::{Found, FromPlugin, LONGEST, ToPlugin};
use rquickjs::{CatchResultExt, Context, Ctx, Exception, Function, Promise, Runtime};
use std::{
    cell::Cell,
    io::{self, BufRead, Read, Write},
    process::exit,
    rc::Rc,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HANDLE,
    Security::{CreateWellKnownSid, PSID, SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_MANDATORY_LABEL, TokenIntegrityLevel, WinUntrustedLabelSid},
    System::{
        SystemServices::SE_GROUP_INTEGRITY,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
};

const MEMORY: usize = 64 << 20;
const STACK: usize = 512 << 10;
/// For starting and for one question, without waiting for pages.
const LONGEST_RUN: Duration = Duration::from_secs(3);

/// What plugins find besides the language itself. `ask` is out of their reach.
const BEFORE: &str = r"(ask, language) => {
    globalThis.language = language;
    globalThis.fetch = url => {
        const r = JSON.parse(ask(String(url)));
        if ('Err' in r) throw new Error(r.Err);
        const { status, text } = r.Ok;
        return { status, ok: status === 200, text: () => text, json: () => JSON.parse(text) };
    };
}";
const ASK: &str = r"async query => {
    if (typeof search !== 'function') throw new Error('there is no function search(query)');
    const some = x => x === undefined || x === null ? null : String(x);
    const all = await search(query) ?? [];
    if (!Array.isArray(all)) throw new Error('search(query) has to return a list');
    return JSON.stringify(all.slice(0, 50).map(i => typeof i === 'object' && i !== null
        ? { title: String(i.title ?? ''), subtitle: some(i.subtitle), open: some(i.open), copy: some(i.copy) }
        : { title: String(i), subtitle: null, open: null, copy: null }));
}";

/// From here on nothing can be written that belongs to anyone, and no other program be touched.
fn give_up_rights() -> windows::core::Result<()> {
    unsafe {
        let mut sid = [0u8; 64];
        let mut size = sid.len() as u32;
        let psid = PSID(sid.as_mut_ptr().cast());
        CreateWellKnownSid(WinUntrustedLabelSid, None, Some(psid), &mut size)?;
        let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: psid, Attributes: SE_GROUP_INTEGRITY as u32 } };
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_DEFAULT, &mut token)?;
        SetTokenInformation(token, TokenIntegrityLevel, (&raw const label).cast(), size_of_val(&label) as u32 + size)
    }
}

fn receive() -> ToPlugin {
    let mut line = vec![];
    match io::stdin().lock().take(LONGEST * 2).read_until(b'\n', &mut line) {
        Ok(n) if n > 0 => serde_json::from_slice(&line).unwrap_or_else(|_| exit(2)),
        _ => exit(0), // Pounce has no more questions
    }
}

fn send(m: &FromPlugin) {
    let mut line = serde_json::to_vec(m).unwrap_or_else(|_| exit(2));
    line.push(b'\n');
    let mut out = io::stdout().lock();
    if out.write_all(&line).and_then(|()| out.flush()).is_err() {
        exit(0);
    }
}

fn answer(ctx: &Ctx, ask: &Function, query: String) -> Result<Vec<Found>, String> {
    let text = ask.call::<_, Promise>((query,)).and_then(|p| p.finish::<String>()).catch(ctx).map_err(|e| e.to_string())?;
    let mut items: Vec<Found> = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    items.retain(|i| !i.title.is_empty());
    Ok(items)
}

fn main() {
    if give_up_rights().is_err() {
        exit(3);
    }
    let ToPlugin::Start { code, language } = receive() else { exit(2) };
    let until = Rc::new(Cell::new(Instant::now() + LONGEST_RUN));
    let runtime = Runtime::new().unwrap_or_else(|_| exit(2));
    runtime.set_memory_limit(MEMORY);
    runtime.set_max_stack_size(STACK);
    let end = until.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > end.get())));
    let context = Context::full(&runtime).unwrap_or_else(|_| exit(2));
    context.with(|ctx| {
        let end = until.clone();
        let page = move |ctx: Ctx, url: String| -> rquickjs::Result<String> {
            let start = Instant::now();
            send(&FromPlugin::WantsPage { url });
            let ToPlugin::Page(p) = receive() else { exit(2) };
            end.set(end.get() + start.elapsed());
            serde_json::to_string(&p).map_err(|e| Exception::throw_message(&ctx, &e.to_string()))
        };
        let start = || -> rquickjs::Result<Function> {
            let before: Function = ctx.eval(BEFORE)?;
            before.call::<_, ()>((Function::new(ctx.clone(), page)?, language))?;
            ctx.eval::<(), _>(code)?;
            ctx.eval(ASK)
        };
        let ask = match start().catch(&ctx) {
            Ok(a) => a,
            Err(e) => {
                send(&FromPlugin::Failed(e.to_string()));
                exit(1);
            }
        };
        send(&FromPlugin::Ready);
        loop {
            let ToPlugin::Ask { query } = receive() else { exit(2) };
            until.set(Instant::now() + LONGEST_RUN);
            send(&answer(&ctx, &ask, query).map_or_else(FromPlugin::Failed, FromPlugin::Items));
        }
    });
}
