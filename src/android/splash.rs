#[cfg(target_os = "android")]
pub fn build_splash_html(target_url: &str) -> String {
    format!(
r#"<!DOCTYPE html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no">
<title>TRUSWAP</title>
<style>
* {{ box-sizing: border-box; margin: 0; padding: 0; -webkit-tap-highlight-color: transparent; }}
body {{
  background-color: #07080b; color: #e2e8f0;
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif;
  min-height: 100vh; display: flex; flex-direction: column; align-items: center; justify-content: center;
  padding: 24px; overflow: hidden; user-select: none;
}}
.bg-grid {{
  position: absolute; inset: 0;
  background-image: linear-gradient(rgba(0, 240, 255, 0.03) 1px, transparent 1px),
    linear-gradient(90deg, rgba(0, 240, 255, 0.03) 1px, transparent 1px);
  background-size: 32px 32px; pointer-events: none;
}}
.splash-container {{
  position: relative; width: 100%; max-width: 360px; display: flex; flex-direction: column;
  align-items: center; text-align: center; z-index: 2;
}}
.brand-title {{
  font-size: 2.2rem; font-weight: 800; letter-spacing: 0.12em;
  background: linear-gradient(135deg, #f5a623 0%, #00f0ff 100%);
  -webkit-background-clip: text; -webkit-text-fill-color: transparent; margin-bottom: 6px;
}}
.brand-tag {{
  display: inline-block; font-size: 0.72rem; letter-spacing: 0.15em; text-transform: uppercase;
  color: #94a3b8; padding: 3px 10px; border-radius: 9999px; background: rgba(255, 255, 255, 0.04);
  border: 1px solid rgba(255, 255, 255, 0.08); margin-bottom: 28px;
}}
.progress-box {{
  width: 100%; background: rgba(15, 23, 42, 0.6); border: 1px solid rgba(0, 240, 255, 0.2);
  border-radius: 12px; padding: 16px; box-shadow: 0 4px 20px rgba(0, 0, 0, 0.4);
}}
.progress-meta {{
  display: flex; justify-content: space-between; align-items: center; font-size: 0.8rem;
  margin-bottom: 10px; font-family: monospace;
}}
.progress-label {{ color: #94a3b8; letter-spacing: 0.05em; font-weight: 500; }}
.progress-pct {{ color: #00f0ff; font-weight: 700; }}
.loader-led-bar {{ display: flex; align-items: center; gap: 8px; width: 100%; margin: 10px 0 16px 0; }}
.loader-led-bar .led-pill {{
  flex: 1; height: 6px; border-radius: 9999px; background: #252f3d; opacity: 0.35;
  transition: opacity 0.3s ease, box-shadow 0.3s ease, background 0.3s ease;
}}
.loader-led-bar .led-pill.state-idle {{ background: #252f3d; box-shadow: none; opacity: 0.35; animation: none; }}
.loader-led-bar .led-pill-1.state-solid {{ background: #10b981; box-shadow: 0 0 10px rgba(16, 185, 129, 0.85); opacity: 1; animation: none; }}
.loader-led-bar .led-pill-2.state-solid {{ background: #eab308; box-shadow: 0 0 10px rgba(234, 179, 8, 0.85); opacity: 1; animation: none; }}
.loader-led-bar .led-pill-3.state-solid {{ background: #f97316; box-shadow: 0 0 10px rgba(249, 115, 22, 0.85); opacity: 1; animation: none; }}
.loader-led-bar .led-pill-4.state-solid {{ background: #ef4444; box-shadow: 0 0 10px rgba(239, 68, 68, 0.85); opacity: 1; animation: none; }}
.loader-led-bar .led-pill-1.state-pulsing {{ background: #10b981; animation: pulse-led-1 1.2s ease-in-out infinite; }}
.loader-led-bar .led-pill-2.state-pulsing {{ background: #eab308; animation: pulse-led-2 1.2s ease-in-out infinite; }}
.loader-led-bar .led-pill-3.state-pulsing {{ background: #f97316; animation: pulse-led-3 1.2s ease-in-out infinite; }}
.loader-led-bar .led-pill-4.state-pulsing {{ background: #ef4444; animation: pulse-led-4 1.2s ease-in-out infinite; }}
@keyframes pulse-led-1 {{ 0%, 100% {{ opacity: 0.25; box-shadow: 0 0 2px rgba(16, 185, 129, 0.2); }} 50% {{ opacity: 0.75; box-shadow: 0 0 8px rgba(16, 185, 129, 0.6); }} }}
@keyframes pulse-led-2 {{ 0%, 100% {{ opacity: 0.25; box-shadow: 0 0 2px rgba(234, 179, 8, 0.2); }} 50% {{ opacity: 0.75; box-shadow: 0 0 8px rgba(234, 179, 8, 0.6); }} }}
@keyframes pulse-led-3 {{ 0%, 100% {{ opacity: 0.25; box-shadow: 0 0 2px rgba(249, 115, 22, 0.2); }} 50% {{ opacity: 0.75; box-shadow: 0 0 8px rgba(249, 115, 22, 0.6); }} }}
@keyframes pulse-led-4 {{ 0%, 100% {{ opacity: 0.25; box-shadow: 0 0 2px rgba(239, 68, 68, 0.2); }} 50% {{ opacity: 0.75; box-shadow: 0 0 8px rgba(239, 68, 68, 0.6); }} }}
.status-desc {{
  margin-top: 14px; font-size: 0.75rem; color: #cbd5e1; font-family: monospace;
  min-height: 18px; letter-spacing: 0.03em; transition: color 0.2s ease;
}}
</style>
</head>
<body>
<div class="bg-grid"></div>
<div class="splash-container">
  <div class="brand-title">TRUSWAP</div>
  <div class="brand-tag">v1.3.0 • P2P Atomic Swaps</div>
  <div class="progress-box">
    <div class="progress-meta">
      <span class="progress-label">STARTUP BOOT</span>
      <span class="progress-pct" id="splash-pct">8%</span>
    </div>
    <div class="loader-led-bar">
      <span class="led-pill led-pill-1 state-pulsing" id="splash-pill-1"></span>
      <span class="led-pill led-pill-2 state-idle" id="splash-pill-2"></span>
      <span class="led-pill led-pill-3 state-idle" id="splash-pill-3"></span>
      <span class="led-pill led-pill-4 state-idle" id="splash-pill-4"></span>
    </div>
    <div class="status-desc" id="splash-desc">Initializing TRUSWAP Sovereign Enclave...</div>
  </div>
</div>
<script>
(function() {{
  const targetUrl = '{target_url}';
  const pctEl = document.getElementById('splash-pct');
  const descEl = document.getElementById('splash-desc');
  const pill1 = document.getElementById('splash-pill-1');
  const pill2 = document.getElementById('splash-pill-2');
  const pill3 = document.getElementById('splash-pill-3');
  const pill4 = document.getElementById('splash-pill-4');

  function setPill(el, index, p, min, max) {{
    if (!el) return;
    if (p >= max) {{
      el.className = 'led-pill led-pill-' + index + ' state-solid';
    }} else if (p >= min) {{
      el.className = 'led-pill led-pill-' + index + ' state-pulsing';
    }} else {{
      el.className = 'led-pill led-pill-' + index + ' state-idle';
    }}
  }}

  function updateLeds(p) {{
    setPill(pill1, 1, p, 0, 25);
    setPill(pill2, 2, p, 25, 50);
    setPill(pill3, 3, p, 50, 75);
    setPill(pill4, 4, p, 75, 100);
  }}

  let currentPct = 8;
  function setProgress(p, text) {{
    const safeP = Math.min(100, Math.max(0, Math.round(p)));
    if (safeP > currentPct) {{
      currentPct = safeP;
    }}
    updateLeds(currentPct);
    if (pctEl) pctEl.textContent = currentPct + '%';
    if (descEl && text) descEl.textContent = text;
  }}

  let isNavigating = false;
  let failCount = 0;

  async function pollStatus() {{
    if (isNavigating) return;
    try {{
      let endpoint = '/api/startup_status';
      try {{
        const u = new URL(targetUrl);
        endpoint = u.origin + '/api/startup_status';
      }} catch (_) {{}}
      const res = await fetch(endpoint, {{ cache: 'no-store' }});
      if (res.ok) {{
        failCount = 0;
        const data = await res.json();
        if (data && typeof data.percent === 'number') {{
          setProgress(data.percent, data.detail);
          if (data.ready) {{
            isNavigating = true;
            clearInterval(pollInterval);
            setProgress(100, "TRUSWAP Console Ready! Launching...");
            setTimeout(() => {{
              window.location.replace(targetUrl);
            }}, 120);
            return;
          }}
        }}
      }} else {{
        failCount++;
      }}
    }} catch (_) {{
      failCount++;
      if (currentPct < 15) {{
        setProgress(currentPct + 1, "Initializing TRUSWAP Sovereign Enclave...");
      }}
    }}

    if (failCount > 100 && !isNavigating) {{
      setProgress(Math.max(currentPct, 20), "Waiting for local TRUSWAP daemon startup...");
    }}
  }}

  const pollInterval = setInterval(pollStatus, 90);
  pollStatus();
}})();
</script>
</body>
</html>"#,
        target_url = target_url
    )
}

