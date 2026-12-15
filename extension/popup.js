const statusText = document.getElementById("status-text");
const pairedSection = document.getElementById("paired-section");
const pairSection = document.getElementById("pair-section");
const daemonDisplay = document.getElementById("daemon-display");
const tabCount = document.getElementById("tab-count");
const tabList = document.getElementById("tab-list");
const pauseBtn = document.getElementById("pause-btn");
const reconnectBtn = document.getElementById("reconnect-btn");
const disconnectBtn = document.getElementById("disconnect-btn");
const daemonUrlInput = document.getElementById("daemon-url");
const credentialInput = document.getElementById("credential");
const connectBtn = document.getElementById("connect-btn");
const confirmSensitive = document.getElementById("confirm-sensitive");
const blockedDomains = document.getElementById("blocked-domains");
const saveGuardBtn = document.getElementById("save-guard-btn");
const feedback = document.getElementById("feedback");

let currentPaused = false;

function showFeedback(text, isError = false) {
  if (!text) {
    feedback.hidden = true;
    feedback.textContent = "";
    feedback.classList.remove("error");
    return;
  }
  feedback.hidden = false;
  feedback.textContent = text;
  feedback.classList.toggle("error", isError);
}

function send(msg) {
  return new Promise((resolve) => {
    chrome.runtime.sendMessage(msg, (resp) => {
      resolve(resp || { ok: false, error: "No response from extension worker" });
    });
  });
}

async function refresh() {
  const state = await send({ type: "get_state" });
  if (!state.ok) {
    statusText.textContent = "Error";
    showFeedback(state.error || "Could not read extension state", true);
    return;
  }

  daemonUrlInput.value = state.daemonUrl || "http://127.0.0.1:4310";
  currentPaused = Boolean(state.paused);

  if (state.paired) {
    pairedSection.hidden = false;
    pairSection.hidden = true;
    daemonDisplay.textContent = state.daemonUrl;
    if (state.connected) {
      statusText.textContent = currentPaused
        ? "Paused"
        : `Connected · ${state.tabs?.length || 0} tabs`;
    } else {
      statusText.textContent = "Reconnecting...";
    }
    pauseBtn.textContent = currentPaused ? "Resume bot control" : "Pause bot control";

    const tabs = Array.isArray(state.tabs) ? state.tabs : [];
    tabCount.textContent = String(tabs.length);
    tabList.innerHTML = "";
    for (const tab of tabs.slice(0, 20)) {
      const li = document.createElement("li");
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `tab-btn${tab.active ? " active" : ""}`;
      btn.textContent = tab.title || tab.url || `Tab ${tab.id}`;
      btn.title = tab.url || "";
      btn.addEventListener("click", async () => {
        await send({ type: "switch_tab", tabId: tab.id });
        refresh();
      });
      li.appendChild(btn);
      tabList.appendChild(li);
    }

    const cfg = state.remoteStatus?.config;
    if (cfg) {
      confirmSensitive.checked = cfg.confirm_sensitive_actions !== false;
      blockedDomains.value = Array.isArray(cfg.blocked_domains) ? cfg.blocked_domains.join("\n") : "";
    }
    if (state.lastError && !state.connected) {
      showFeedback(state.lastError, true);
    } else {
      showFeedback("");
    }
  } else {
    pairedSection.hidden = true;
    pairSection.hidden = false;
    statusText.textContent = "Not paired";
  }
}

connectBtn.addEventListener("click", async () => {
  const daemonUrl = daemonUrlInput.value.trim();
  const credential = credentialInput.value.trim();
  if (!credential) {
    showFeedback("Paste a pairing link, pairing code, or token first.", true);
    return;
  }
  connectBtn.disabled = true;
  showFeedback("Connecting...");
  const res = await send({ type: "pair", daemonUrl, credential });
  connectBtn.disabled = false;
  if (!res.ok) {
    showFeedback(res.error || "Could not connect", true);
    return;
  }
  credentialInput.value = "";
  showFeedback("Paired with Taskmaster.");
  setTimeout(refresh, 350);
});

pauseBtn.addEventListener("click", async () => {
  await send({ type: "set_paused", paused: !currentPaused });
  refresh();
});

reconnectBtn.addEventListener("click", async () => {
  showFeedback("Reconnecting...");
  await send({ type: "reconnect" });
  setTimeout(refresh, 400);
});

disconnectBtn.addEventListener("click", async () => {
  await send({ type: "disconnect" });
  showFeedback("Disconnected.");
  refresh();
});

saveGuardBtn.addEventListener("click", async () => {
  const domains = blockedDomains.value
    .split(/\r?\n|,/)
    .map((s) => s.trim())
    .filter(Boolean);
  const res = await send({
    type: "save_config",
    patch: {
      confirm_sensitive_actions: confirmSensitive.checked,
      blocked_domains: domains,
    },
  });
  if (!res.ok) {
    showFeedback(res.error || "Could not save rules", true);
    return;
  }
  showFeedback("Safety rules saved.");
});

refresh();
