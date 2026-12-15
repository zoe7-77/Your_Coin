const el = id => document.getElementById(id);
const log = message => { el('log').textContent = message; };
const online = location.pathname.startsWith('/wallet/');
let session, timer;
function lock() {
    clearTimeout(timer);
    session?.controller.abort();
    session?.wallet.free();
    session = null;
    el('secret').value = el('api').value = el('amt').value = '';
    el('pubkey').textContent = el('balance').textContent = '';
    el('account').hidden = el('check').hidden = el('lock').hidden = true;
    el('login').hidden = false;
    el('network').textContent = location.origin;
    log('钱包已锁定');
}
function activity() {
    clearTimeout(timer);
    timer = setTimeout(lock, 60000);
}
async function request(s, path, body) {
    const res = await fetch(path, {
        method: body ? 'POST' : 'GET', body, cache: 'no-store', redirect: 'error',
        signal: s.controller.signal, credentials: 'omit',
        headers: {'x-api-key': s.api, 'content-type': 'application/json'}
    });
    if (res.status === 401) throw Error('节点 API 密钥无效');
    if (!res.ok) throw Error('节点拒绝请求，请刷新余额并检查输入 (' + res.status + ')');
    return res.text();
}
async function refresh(s) {
    const raw = await request(s, '/wallet/state');
    if (session !== s) throw Error('会话已结束');
    const state = JSON.parse(raw);
    const chain = state.chain_id.join(',');
    if (s.chain && s.chain !== chain) throw Error('节点网络已改变，请锁定并重新连接');
    s.chain = chain;
    const from = state.accounts.indexOf(s.wallet.public_key());
    if (from <= 0 || !state.display[from]) throw Error('节点没有与该私钥匹配的可用账户');
    s.from = from;
    el('network').textContent = state.chain + ' · ' + location.origin;
    el('owner').textContent = '账户 ' + from;
    el('fee').textContent = state.fee_display;
    el('height').textContent = '区块高度 ' + state.height;
    el('balance').textContent = BigInt(state.display[from]).toLocaleString('en-US');
    return {raw, state};
}
async function check(s) {
    const id = s.pending;
    const {height} = JSON.parse(await request(s, '/receipt/' + id));
    if (session !== s || id !== s.pending) return false;
    if (height === null) return false;
    await refresh(s);
    s.pending = null;
    el('check').hidden = true;
    el('send').disabled = false;
    log('已确认 · 区块 ' + height + ' · ' + id);
    return true;
}
async function submit(s, to, amount) {
    const {raw, state} = await refresh(s);
    if (to === s.from || !state.accounts[to] || !/^([0-9a-f]{96})$/.test(state.accounts[to]))
        throw Error('请选择其他已有公钥的账户');
    if (amount + BigInt(state.fee_display) > BigInt(state.display[s.from])) throw Error('余额不足');
    if (!confirm(state.chain + ' · 账户 ' + s.from + ' → ' + to + '\n收款公钥 ' + state.accounts[to] + '\n确认转账 ' + amount + '，另付手续费 ' + state.fee_display + '？\n签名后 16 个区块内有效，节点可更新见证。')) return;
    const signed = s.wallet.sign(raw, s.from, to, amount);
    const hash = await crypto.subtle.digest('SHA-256', Uint8Array.from(JSON.parse(signed).sig));
    const id = Array.from(new Uint8Array(hash), b => b.toString(16).padStart(2,'0')).join('');
    await request(s, '/transfer', signed);
    if (session !== s) return;
    s.pending = id;
    el('amt').value = '';
    log('已进入交易池，等待确认 · ' + id);
    for (let i = 0; i < 20 && session === s; i++) {
        await new Promise(resolve => setTimeout(resolve, 1000));
        if (session !== s || await check(s)) return;
    }
    if (session === s) log('尚未确认，请勿重复提交 · ' + id);
}
try {
    const {default: init, NodeWallet, wallet_pubkey, balance_of, transfer} = await import('./pkg/your_coin.js');
    await init();
    if (online) {
        if (!window.isSecureContext) throw Error('请使用 HTTPS 或本机回环地址');
        el('network').textContent = location.origin;
        el('login').hidden = false;
        el('lock').onclick = lock;
        for (const name of ['pointerdown','keydown','input']) document.addEventListener(name, activity);
        el('connect').onclick = () => connect(false);
        el('register').onclick = () => connect(true);
        async function connect(register) {
            el('register').disabled = true;
            el('connect').disabled = true;
            log('正在连接…');
            try {
                const wallet = new NodeWallet(el('secret').value);
                const s = session = {wallet, api: el('api').value, controller: new AbortController()};
                el('secret').value = el('api').value = '';
                if (register) {
                    const raw = await request(s, '/wallet/state');
                    if (session !== s) return;
                    const state = JSON.parse(raw);
                    s.chain = state.chain_id.join(',');
                    if (state.accounts.includes(wallet.public_key())) throw Error('此公钥已注册，请直接连接');
                    if (!confirm(state.chain + ' · 注册零余额账户，确认已备份私钥？\n' + wallet.public_key())) return lock();
                    await request(s, '/register', wallet.register(raw));
                    log('已提交注册，等待节点确认…');
                    for (let i = 0; i < 20; i++) {
                        await new Promise(resolve => setTimeout(resolve, 1000));
                        if (session !== s) return;
                        const current = JSON.parse(await request(s, '/wallet/state'));
                        if (current.accounts.includes(wallet.public_key())) break;
                        if (i === 19) throw Error('注册尚未确认，请稍后重新连接');
                    }
                }
                await refresh(s);
                el('pubkey').textContent = wallet.public_key();
                el('login').hidden = true;
                el('account').hidden = el('refresh').hidden = el('lock').hidden = false;
                el('send').textContent = '签名并提交';
                el('send').disabled = false;
                log('');
            } catch (e) { lock(); log(e.message); }
            finally { el('connect').disabled = el('register').disabled = false; }
        };
        el('refresh').onclick = () => refresh(session).catch(e => log(e.message));
        el('check').onclick = () => check(session).then(ok => { if (!ok) log('尚未确认 · ' + session.pending); }).catch(e => log(e.message));
    } else {
        el('title').textContent = '本地模拟钱包';
        el('network').textContent = '仅模拟，刷新后重置。连接真实节点请打开该节点的 /wallet/ 页面。';
        el('account').hidden = false;
        el('pubkey').textContent = wallet_pubkey();
        el('balance').textContent = balance_of(1).toLocaleString('en-US');
        el('send').disabled = false;
    }
    document.querySelector('form').onsubmit = async event => {
        event.preventDefault();
        const s = session;
        if (el('send').disabled || (online && !s)) return;
        el('send').disabled = true;
        try {
            const to = el('to').value.trim(), amount = el('amt').value.trim();
            if (!/^[1-9]\d{0,9}$/.test(to) || Number(to) > 4294967295 || !/^[1-9]\d{0,19}$/.test(amount) || BigInt(amount) > 18446744073709551615n)
                throw Error('请输入有效的账户编号和正整数金额');
            if (online) return await submit(s, Number(to), BigInt(amount));
            if (Number(to) > 2 || BigInt(amount) > balance_of(1)) throw Error('账户编号或余额超限');
            const tx = transfer(Number(to), BigInt(amount));
            el('balance').textContent = balance_of(1).toLocaleString('en-US');
            log('签名和验证成功，账户 ' + to + ' 余额为 ' + balance_of(Number(to)) + '。交易大小 ' + tx.length + ' 字节。');
            el('amt').value = '';
        } catch (error) { if (session === s) log(error.message); }
        finally {
            if (session === s) {
                el('send').disabled = !!s?.pending;
                el('check').hidden = !s?.pending;
            }
        }
    };
} catch (error) { log('请先构建 WASM 并使用本机 HTTP 服务或 HTTPS 打开。' + error.message); }
