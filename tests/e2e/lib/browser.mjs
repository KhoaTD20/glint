// Drives a real browser for setup.ps1: it downloads a file the way a person's click does, and then says where on the
// screen the browser's own button is that shows the file in its folder. The click itself is setup.ps1's, with the mouse.
//
// Usage: node browser.mjs <chrome|edge|firefox> <folder> <name of the file>
//
// In the folder it writes ready.json ({ x, y }, pixels of the screen) once the button is there, or failed.txt with
// why it isn't. It closes the browser and ends when the folder has a file called quit, or after five minutes.

import { spawn } from "node:child_process";
import { existsSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";

const [kind, folder, name] = process.argv.slice(2);
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const { PROGRAMFILES, "PROGRAMFILES(X86)": PROGRAMFILES_X86, USERPROFILE, GECKOWEBDRIVER } = process.env;

/** Tries `what` until it gives something, for `seconds`. */
async function until(seconds, called, what) {
    const end = Date.now() + seconds * 1000;
    let last;
    while (Date.now() < end) {
        try {
            const got = await what();
            if (got) return got;
        } catch (error) {
            last = error;
        }
        await wait(200);
    }
    throw new Error(`${called} did not come${last ? `: ${last.message}` : ""}`);
}

// Runs in the page with the browser's downloads, whose parts are in shadow roots.
const FIND = `(() => {
    const all = (root) => [...root.querySelectorAll("*")].flatMap((e) => [e, ...(e.shadowRoot ? all(e.shadowRoot) : [])]);
    const said = (e) => [e.title, e.getAttribute("aria-label"), e.childElementCount ? "" : e.textContent].join(" ");
    if (globalThis.labels) return all(document).filter((e) => !["style", "script"].includes(e.localName)).map((e) => e.localName + ":" + said(e).replace(/\\s+/g, " ").trim()).filter((t) => !t.endsWith(":")).join(" | ").slice(0, 3000);
    const button = all(document).find((e) => (globalThis.wanted ?? /show in folder|open containing folder/i).test(said(e)) && e.getBoundingClientRect().width > 0);
    if (!button) return null;
    const r = button.getBoundingClientRect();
    const edge = (outerWidth - innerWidth) / 2;
    return {
        x: Math.round((screenX + edge + r.x + r.width / 2) * devicePixelRatio),
        y: Math.round((screenY + outerHeight - innerHeight - edge + r.y + r.height / 2) * devicePixelRatio),
    };
})()`;

/** Chrome and Edge, by the protocol of their developer tools. */
async function chromium(program, downloads, url) {
    const port = 9333;
    const at = `http://127.0.0.1:${port}/json`;
    const browser = spawn(program, [
        `--remote-debugging-port=${port}`,
        `--user-data-dir=${join(folder, "profile")}`,
        "--no-first-run",
        "--no-default-browser-check",
        "--lang=en-US",
        "--window-position=0,0",
        "--window-size=1000,700",
        "about:blank",
    ]);
    const page = async (find) => (await (await fetch(at)).json()).find((t) => t.type === "page" && find(t.url));
    const first = await until(60, "the browser's window", () => page((at) => at === "about:blank"));
    const socket = new WebSocket(first.webSocketDebuggerUrl);
    await new Promise((open, fail) => {
        socket.onopen = open;
        socket.onerror = () => fail(new Error("the browser does not listen"));
    });
    let asked = 0;
    const answers = new Map();
    socket.onmessage = ({ data }) => {
        const { id, result, error } = JSON.parse(data);
        answers.get(id)?.(error ? { error } : result);
    };
    const ask = (method, params) =>
        new Promise((answer) => {
            answers.set(++asked, answer);
            socket.send(JSON.stringify({ id: asked, method, params }));
        });
    await ask("Page.navigate", { url });
    await until(30, "the file", () => existsSync(join(USERPROFILE, "Downloads", name)));
    await ask("Page.navigate", { url: downloads });
    const place = await until(20, "the button", async () => {
        const { result } = await ask("Runtime.evaluate", { expression: FIND, returnByValue: true });
        return result?.value;
    }).catch(async (error) => {
        const { result } = await ask("Runtime.evaluate", { expression: `globalThis.labels = 1; ${FIND}`, returnByValue: true });
        const tabs = (await (await fetch(at)).json()).map((t) => `${t.type} ${t.url}`).join(" ; ");
        throw new Error(`${error.message}; the page has ${JSON.stringify(result)}; tabs: ${tabs}`);
    });
    const evaluate = async (expression) => (await ask("Runtime.evaluate", { expression, returnByValue: true, userGesture: true })).result?.value;
    // Where the button for the whole folder is. Chrome's is in the menu of the page's toolbar.
    const showFolder = async () => {
        const find = `globalThis.wanted = /open downloads folder/i; ${FIND}`;
        let at = await evaluate(find);
        if (!at) {
            await evaluate(`(() => { const all = (root) => [...root.querySelectorAll("*")].flatMap((e) => [e, ...(e.shadowRoot ? all(e.shadowRoot) : [])]);
                all(document).find((e) => e.id === "moreActions" || /^more actions$/i.test(e.title ?? ""))?.click(); })()`);
            await wait(800);
            at = await evaluate(find);
        }
        return at ? JSON.stringify(at) : "none: " + (await evaluate(`globalThis.labels = 1; const t = ${FIND}; globalThis.labels = 0; t`));
    };
    return { place, showFolder, close: () => ask("Browser.close").then(() => browser.kill()) };
}

/** Firefox, by its driver, whose scripts may run in the browser's own window. */
async function firefox(url) {
    const port = 4446;
    const driver = spawn(join(GECKOWEBDRIVER, "geckodriver.exe"), ["--port", `${port}`, "--allow-system-access"]);
    const send = async (method, path, body) => {
        const headers = { "Content-Type": "application/json" };
        const said = await fetch(`http://127.0.0.1:${port}${path}`, { method, headers, body: body && JSON.stringify(body) });
        const { value } = await said.json();
        if (!said.ok) throw new Error(value?.message ?? said.statusText);
        return value;
    };
    await until(30, "the driver", () => send("GET", "/status"));
    const { sessionId } = await send("POST", "/session", { capabilities: {
            alwaysMatch: {
                pageLoadStrategy: "none",
                "moz:firefoxOptions": { args: process.env.DEELEVATE ? [] : ["--no-deelevate"] },
            },
        } });
    const session = `/session/${sessionId}`;
    await send("POST", `${session}/window/rect`, { x: 0, y: 0, width: 1000, height: 700 });
    await send("POST", `${session}/url`, { url });
    await until(30, "the file", () => existsSync(join(USERPROFILE, "Downloads", name)));
    await send("POST", `${session}/moz/context`, { context: "chrome" });
    const run = (script) => send("POST", `${session}/execute/sync`, { script, args: [] });
    await run(`gBrowser.selectedTab = gBrowser.addTrustedTab("about:downloads");`);
    const place = await until(30, "the button", () =>
        run(`const page = gBrowser.selectedBrowser.contentWindow;
            const button = page.document.querySelector(".downloadButton");
            const r = button?.getBoundingClientRect();
            return r?.width ? {
                x: Math.round((page.mozInnerScreenX + r.x + r.width / 2) * page.devicePixelRatio),
                y: Math.round((page.mozInnerScreenY + r.y + r.height / 2) * page.devicePixelRatio),
            } : null;`),
    );
    return { place, close: () => send("DELETE", session).then(() => driver.kill()) };
}

const server = createServer((_, answer) => {
    answer.writeHead(200, {
        "Content-Type": "application/octet-stream",
        "Content-Disposition": `attachment; filename*=UTF-8''${encodeURIComponent(name)}`,
    });
    answer.end("x");
});
await new Promise((listening) => server.listen(0, "127.0.0.1", listening));
const url = `http://127.0.0.1:${server.address().port}/`;
let close = () => {};
try {
    const drivers = {
        chrome: () => chromium(join(PROGRAMFILES, "Google/Chrome/Application/chrome.exe"), "chrome://downloads", url),
        edge: () => chromium(join(PROGRAMFILES_X86, "Microsoft/Edge/Application/msedge.exe"), "edge://downloads/all", url),
        firefox: () => firefox(url),
    };
    const driven = await drivers[kind]();
    close = driven.close;
    // What the browser shows of a download by itself goes meanwhile: it can be over the button.
    await wait(6000);
    writeFileSync(join(folder, "ready.json"), JSON.stringify(driven.place));
    await until(300, "the end", async () => {
        if (existsSync(join(folder, "folder"))) {
            rmSync(join(folder, "folder"));
            writeFileSync(join(folder, "folder.txt"), `${await driven.showFolder?.()}`);
        }
        return existsSync(join(folder, "quit"));
    });
} catch (error) {
    writeFileSync(join(folder, "failed.txt"), `${error.stack}`);
}
await Promise.race([Promise.resolve(close()).catch(() => {}), wait(5000)]);
process.exit();
