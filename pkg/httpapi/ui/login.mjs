// Public OAuth client. Only pending PKCE data survives the round trip in this
// tab. The bearer token goes straight to the in-memory inspector session.
const key = 'comitia.inspector.pending';
const options = {cache:'no-store', credentials:'omit', redirect:'error', referrerPolicy:'origin'};
const encode = bytes => btoa(String.fromCharCode(...bytes)).replaceAll('+','-').replaceAll('/','_').replaceAll('=','');
const random = () => encode(crypto.getRandomValues(new Uint8Array(32)));

async function start(provider) {
  const verifier = random(), state = random();
  const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier));
  const target = new URL(provider.authorization_endpoint);
  if (target.protocol !== 'https:' || target.origin !== new URL(provider.issuer).origin) throw new Error();
  target.search = new URLSearchParams({
    response_type:'code', response_mode:'fragment',
    client_id:provider.client_id, redirect_uri:provider.redirect_uri, scope:provider.scope,
    state, code_challenge_method:'S256', code_challenge:encode(new Uint8Array(hash))
  });
  sessionStorage.setItem(key, JSON.stringify({
    state, verifier, issuer:provider.issuer, client:provider.client_id, deadline:Date.now()+300000
  }));
  location.assign(target);
}

export async function browserLogin(button, error, connect) {
  const params = new URLSearchParams(location.hash.slice(1));
  const callback = params.has('code') || params.has('error') || params.has('state');
  // Drop the fragment before any asynchronous work or navigation.
  if (callback) history.replaceState(null, '', location.pathname);
  const failed = () => { error.textContent = 'Sign-in failed. Try again or use a session credential.'; };
  try {
    let pending;
    if (callback) {
      const item = sessionStorage.getItem(key);
      sessionStorage.removeItem(key);
      pending = JSON.parse(item);
    }
    const response = await fetch('/auth/options', options);
    if (!response.ok) throw new Error();
    const provider = await response.json();
    if (provider.enabled === false || new URL(provider.redirect_uri).origin !== location.origin) {
      if (callback) failed();
      return;
    }
    button.hidden = false;
    button.addEventListener('click', () => {
      button.disabled = true;
      start(provider).catch(() => {button.disabled = false; failed();});
    });
    if (!callback) return;
    if (!pending || Date.now() >= pending.deadline || location.href !== provider.redirect_uri ||
        pending.issuer !== provider.issuer || pending.client !== provider.client_id ||
        params.has('error') || params.getAll('code').length !== 1 || !params.get('code') ||
        params.getAll('state').length !== 1 || params.get('state') !== pending.state ||
        (params.has('iss') && (params.getAll('iss').length !== 1 || params.get('iss') !== provider.issuer))) {
      throw new Error();
    }
    const exchange = await fetch('/auth/exchange', {
      ...options, method:'POST', headers:{'Content-Type':'application/json'},
      body:JSON.stringify({code:params.get('code'), verifier:pending.verifier})
    });
    if (!exchange.ok) throw new Error();
    const {access_token} = await exchange.json();
    if (!access_token) throw new Error();
    await connect(access_token);
  } catch { failed(); }
}
