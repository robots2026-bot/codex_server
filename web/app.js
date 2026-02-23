const { createApp, nextTick } = Vue;

createApp({
  data() {
    return {
      instances: [],
      selectedInstanceId: null,
      conversationByInstance: {},
      text: "",
      pendingImages: [],
      events: [],
      sidebarCollapsed: false,
      instanceDrawerOpen: false,
      instanceActionOpen: false,
      instanceDetailOpen: false,
      stopConfirmOpen: false,
      dirPickerOpen: false,
      moreMenuOpen: false,
      settingsOpen: false,
      settingsMode: "create",
      modelPickerOpen: false,
      resumePickerOpen: false,
      directoryEntries: [],
      dirCurrentPath: "",
      dirParentPath: null,
      dirPathInput: "",
      form: {
        id: "",
        name: "",
        cwd: "",
        port: null,
      },
      commonModels: ["gpt-5.3-codex", "gpt-5.3", "gpt-5", "gpt-4.1"],
      selectedModelOption: "gpt-5.3-codex",
      customModelName: "",
      recordedConversations: [],
      loading: {
        list: false,
        createInstance: false,
        deleteInstance: false,
        start: false,
        stop: false,
        createConversation: false,
        sendMessage: false,
        listDirs: false,
      },
      notice: null,
      streamAbortController: null,
      streamStopRequested: false,
    };
  },
  computed: {
    selectedInstance() {
      return this.instances.find((x) => x.id === this.selectedInstanceId) || null;
    },
    activeConversation() {
      if (!this.selectedInstanceId) return null;
      return this.conversationByInstance[this.selectedInstanceId] || null;
    },
    activeMessages() {
      return this.activeConversation?.messages || [];
    },
    canSend() {
      const raw = this.text.trim();
      return !!this.selectedInstance?.running && (!!raw || this.pendingImages.length > 0);
    },
    prettyEvents() {
      return JSON.stringify(this.events, null, 2);
    },
  },
  methods: {
    closeActionMenus() {
      this.instanceActionOpen = false;
      this.moreMenuOpen = false;
    },
    handleDocumentPointerDown(event) {
      const target = event?.target;
      if (!(target instanceof Element)) return;
      if (target.closest(".action-wrap")) return;
      this.closeActionMenus();
    },
    openSettings(mode = "create") {
      this.settingsMode = mode === "delete" ? "delete" : "create";
      this.instanceDrawerOpen = false;
      this.settingsOpen = true;
    },
    readUrlState() {
      const params = new URLSearchParams(window.location.search);
      const instanceId = (params.get("instance") || "").trim() || null;
      const conversationId = (params.get("conversation") || "").trim() || null;
      return { instanceId, conversationId };
    },
    writeUrlState(instanceId, conversationId = null, replace = true) {
      const url = new URL(window.location.href);
      if (instanceId) {
        url.searchParams.set("instance", instanceId);
      } else {
        url.searchParams.delete("instance");
      }
      if (conversationId) {
        url.searchParams.set("conversation", conversationId);
      } else {
        url.searchParams.delete("conversation");
      }
      if (replace) {
        window.history.replaceState(null, "", url.toString());
      } else {
        window.history.pushState(null, "", url.toString());
      }
    },
    syncUrlState(replace = true) {
      const instanceId = this.selectedInstanceId || null;
      const conversationId = instanceId
        ? this.conversationByInstance[instanceId]?.id || null
        : null;
      this.writeUrlState(instanceId, conversationId, replace);
    },
    async api(path, options = {}) {
      const resp = await fetch(path, {
        headers: { "content-type": "application/json", ...(options.headers || {}) },
        ...options,
      });
      const isJson = resp.headers.get("content-type")?.includes("application/json");
      const body = isJson ? await resp.json() : await resp.text();
      if (!resp.ok) {
        const detail = (body && body.detail) || `HTTP ${resp.status}`;
        throw new Error(detail);
      }
      return body;
    },
    async postSse(path, payload, onMessage, options = {}) {
      const resp = await fetch(path, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(payload),
        signal: options.signal,
      });
      if (!resp.ok) {
        const text = await resp.text();
        let detail = text;
        try {
          const parsed = JSON.parse(text);
          detail = parsed.detail || text;
        } catch (_) {}
        throw new Error(detail || `HTTP ${resp.status}`);
      }
      if (!resp.body) {
        throw new Error("stream body is empty");
      }

      const reader = resp.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";

      const parseAndEmit = async (raw) => {
        const lines = raw.split(/\r?\n/);
        const dataLines = [];
        for (const line of lines) {
          if (line.startsWith("data:")) {
            dataLines.push(line.slice(5).trimStart());
          }
        }
        if (!dataLines.length) return;
        const dataStr = dataLines.join("\n");
        const payloadObj = JSON.parse(dataStr);
        await onMessage(payloadObj);
      };

      while (true) {
        const { value, done } = await reader.read();
        buffer += decoder.decode(value || new Uint8Array(), { stream: !done }).replace(/\r\n/g, "\n");
        let idx = buffer.indexOf("\n\n");
        while (idx >= 0) {
          const rawEvent = buffer.slice(0, idx);
          buffer = buffer.slice(idx + 2);
          if (rawEvent.trim()) {
            await parseAndEmit(rawEvent);
          }
          idx = buffer.indexOf("\n\n");
        }
        if (done) {
          if (buffer.trim()) {
            await parseAndEmit(buffer);
          }
          break;
        }
      }
    },
    isAbortError(err) {
      if (!err) return false;
      if (err.name === "AbortError") return true;
      const msg = String(err.message || "");
      return /abort|aborted|cancelled/i.test(msg);
    },
    stopStreamingMessage() {
      if (!this.loading.sendMessage || !this.streamAbortController) return;
      this.streamStopRequested = true;
      this.streamAbortController.abort();
    },
    extractAssistantTextFromEvent(event) {
      const params = event?.params || event || {};
      if (typeof params.assistant_text === "string" && params.assistant_text.trim()) {
        return params.assistant_text;
      }
      if (typeof params.text === "string" && params.text.trim()) {
        return params.text;
      }
      if (typeof params.message?.text === "string" && params.message.text.trim()) {
        return params.message.text;
      }
      if (typeof params.msg?.message === "string" && params.msg.message.trim()) {
        return params.msg.message;
      }
      return "";
    },
    toast(text, type = "ok") {
      this.notice = { text, type };
      setTimeout(() => {
        if (this.notice?.text === text) this.notice = null;
      }, 2200);
    },
    cwdBase(cwd) {
      const clean = (cwd || "").replace(/[\\/]+$/, "");
      const parts = clean.split(/[\\/]/).filter(Boolean);
      return parts[parts.length - 1] || cwd || "unknown";
    },
    displayInstanceName(inst) {
      return this.cwdBase(inst.cwd);
    },
    async scrollMessagePaneToBottom(force = true) {
      await nextTick();
      const pane = this.$refs.messagePane;
      if (!pane) return;
      const distanceToBottom = pane.scrollHeight - pane.scrollTop - pane.clientHeight;
      const nearBottom = distanceToBottom < 80;
      if (!force && !nearBottom && !this.loading.sendMessage) {
        return;
      }
      pane.scrollTop = pane.scrollHeight;
      requestAnimationFrame(() => {
        if (this.$refs.messagePane === pane) {
          pane.scrollTop = pane.scrollHeight;
        }
      });
      setTimeout(() => {
        if (this.$refs.messagePane === pane) {
          pane.scrollTop = pane.scrollHeight;
        }
      }, 0);
    },
    formatBytes(bytes) {
      if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
      const units = ["B", "KB", "MB", "GB"];
      let value = bytes;
      let idx = 0;
      while (value >= 1024 && idx < units.length - 1) {
        value /= 1024;
        idx += 1;
      }
      return `${value.toFixed(idx === 0 ? 0 : 1)} ${units[idx]}`;
    },
    triggerImagePick() {
      if (this.loading.sendMessage || !this.selectedInstance?.running) return;
      this.$refs.imageInput?.click();
    },
    readFileAsDataUrl(file) {
      return new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(reader.result);
        reader.onerror = () => reject(new Error("读取图片失败"));
        reader.readAsDataURL(file);
      });
    },
    async onImageSelected(event) {
      const files = Array.from(event?.target?.files || []);
      if (!files.length) return;
      const maxImages = 3;
      const maxBytes = 4 * 1024 * 1024;
      if (this.pendingImages.length >= maxImages) {
        this.toast(`最多添加 ${maxImages} 张图片`, "err");
        event.target.value = "";
        return;
      }
      for (const file of files) {
        if (!file.type.startsWith("image/")) continue;
        if (this.pendingImages.length >= maxImages) break;
        if (file.size > maxBytes) {
          this.toast(`图片 ${file.name} 超过 4MB`, "err");
          continue;
        }
        try {
          const dataUrl = await this.readFileAsDataUrl(file);
          this.pendingImages.push({
            id: `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
            name: file.name,
            size: file.size,
            dataUrl: String(dataUrl),
          });
        } catch (e) {
          this.toast(e.message, "err");
        }
      }
      event.target.value = "";
    },
    removePendingImage(id) {
      this.pendingImages = this.pendingImages.filter((x) => x.id !== id);
    },
    buildPayloadText(baseText) {
      const cleanText = (baseText || "").trim();
      if (!this.pendingImages.length) return cleanText;
      const blocks = this.pendingImages.map(
        (img) => `[image:${img.name}]\n![](${img.dataUrl})`,
      );
      return [cleanText, ...blocks].filter(Boolean).join("\n\n");
    },
    buildDisplayUserText(baseText) {
      const cleanText = (baseText || "").trim();
      if (!this.pendingImages.length) {
        return cleanText;
      }
      const names = this.pendingImages.map((x) => x.name).join("，");
      const attachLine = `[已附加 ${this.pendingImages.length} 张图片] ${names}`;
      return [cleanText, attachLine].filter(Boolean).join("\n");
    },
    ensureConversationRecord(instanceId, conversationId) {
      let conv = this.conversationByInstance[instanceId];
      if (!conv || conv.id !== conversationId) {
        conv = { id: conversationId, title: "会话", messages: [] };
        this.conversationByInstance[instanceId] = conv;
      }
      return conv;
    },
    async loadInstances() {
      this.loading.list = true;
      try {
        this.instances = await this.api("/api/instances", { method: "GET", headers: {} });
        for (const inst of this.instances) {
          if (inst.active_conversation_id) {
            this.ensureConversationRecord(inst.id, inst.active_conversation_id);
          }
        }
        const { instanceId: urlInstanceId, conversationId: urlConversationId } = this.readUrlState();
        let targetInstanceId = null;
        if (urlInstanceId && this.instances.some((x) => x.id === urlInstanceId)) {
          targetInstanceId = urlInstanceId;
        } else if (this.selectedInstanceId && this.instances.some((x) => x.id === this.selectedInstanceId)) {
          targetInstanceId = this.selectedInstanceId;
        } else if (this.instances.length > 0) {
          targetInstanceId = this.instances[0].id;
        }

        if (targetInstanceId) {
          if (urlConversationId && targetInstanceId === urlInstanceId) {
            this.ensureConversationRecord(targetInstanceId, urlConversationId);
          }
          await this.selectInstance(targetInstanceId);
          if (urlConversationId && targetInstanceId === urlInstanceId) {
            await this.restoreConversationFromUrl(targetInstanceId, urlConversationId);
          }
          await this.scrollMessagePaneToBottom(true);
          setTimeout(() => {
            this.scrollMessagePaneToBottom(true);
          }, 0);
        }
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.list = false;
      }
    },
    async restoreConversationFromUrl(instanceId, conversationId) {
      const inst = this.instances.find((x) => x.id === instanceId);
      if (!inst || !inst.running || !conversationId) {
        return;
      }
      try {
        const data = await this.api(`/api/instances/${instanceId}/conversations/resume`, {
          method: "POST",
          body: JSON.stringify({ conversation_id: conversationId }),
        });
        const conv = this.ensureConversationRecord(instanceId, data.conversation_id);
        conv.messages = Array.isArray(data.initial_messages) ? data.initial_messages : [];
        this.syncUrlState();
        await this.scrollMessagePaneToBottom(true);
      } catch (e) {
        this.toast(`恢复会话失败: ${e.message}`, "err");
      }
    },
    async selectInstance(id) {
      this.selectedInstanceId = id;
      this.instanceDrawerOpen = false;
      this.instanceActionOpen = false;
      this.moreMenuOpen = false;
      this.events = [];
      this.text = "";
      await this.ensureDefaultConversation(id);
      this.syncUrlState();
      await this.scrollMessagePaneToBottom();
    },
    async ensureDefaultConversation(instanceId) {
      if (this.conversationByInstance[instanceId]) {
        return;
      }
      const inst = this.instances.find((x) => x.id === instanceId);
      if (!inst || !inst.running) {
        return;
      }
      await this.createConversation(instanceId, true);
    },
    async createInstance(closeDrawer = false) {
      this.loading.createInstance = true;
      try {
        const createdId = this.form.id;
        const payload = {
          id: createdId,
          name: this.form.name,
          cwd: this.form.cwd,
          port: this.form.port ? Number(this.form.port) : null,
          auto_start: false,
        };
        await this.api("/api/instances", {
          method: "POST",
          body: JSON.stringify(payload),
        });
        this.form.id = "";
        this.form.name = "";
        this.form.cwd = "";
        this.form.port = null;
        await this.loadInstances();
        if (createdId && this.instances.some((x) => x.id === createdId)) {
          await this.selectInstance(createdId);
        }
        if (closeDrawer) {
          this.instanceDrawerOpen = false;
        }
        this.toast("实例已创建");
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.createInstance = false;
      }
    },
    async openDirPicker() {
      this.dirPickerOpen = true;
      await this.browseDirectories(this.form.cwd || null);
    },
    closeDirPicker() {
      this.dirPickerOpen = false;
    },
    async browseDirectories(path = null) {
      this.loading.listDirs = true;
      try {
        const params = new URLSearchParams();
        const target = (path || "").trim();
        if (target) {
          params.set("path", target);
        }
        const query = params.toString();
        const data = await this.api(`/api/fs/dirs${query ? `?${query}` : ""}`, {
          method: "GET",
          headers: {},
        });
        this.directoryEntries = Array.isArray(data.dirs) ? data.dirs : [];
        this.dirCurrentPath = data.current || "";
        this.dirParentPath = data.parent || null;
        this.dirPathInput = this.dirCurrentPath;
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.listDirs = false;
      }
    },
    async browseParentDirectory() {
      if (!this.dirParentPath) return;
      await this.browseDirectories(this.dirParentPath);
    },
    useCurrentDirectory() {
      if (!this.dirCurrentPath) return;
      this.form.cwd = this.dirCurrentPath;
      this.closeDirPicker();
    },
    async deleteInstance(id) {
      this.loading.deleteInstance = true;
      try {
        await this.api(`/api/instances/${id}`, { method: "DELETE", headers: {} });
        delete this.conversationByInstance[id];
        if (this.selectedInstanceId === id) {
          this.selectedInstanceId = null;
        }
        await this.loadInstances();
        this.toast("实例已删除");
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.deleteInstance = false;
      }
    },
    async startInstance() {
      if (!this.selectedInstance) return;
      this.loading.start = true;
      try {
        await this.api(`/api/instances/${this.selectedInstance.id}/start`, { method: "POST", body: "{}" });
        await this.loadInstances();
        await this.ensureDefaultConversation(this.selectedInstanceId);
        this.toast("实例已启动");
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.start = false;
      }
    },
    async stopInstance() {
      if (!this.selectedInstance) return;
      this.loading.stop = true;
      try {
        await this.api(`/api/instances/${this.selectedInstance.id}/stop`, { method: "POST", body: "{}" });
        await this.loadInstances();
        this.toast("实例已停止");
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.stop = false;
      }
    },
    openStopConfirm() {
      if (!this.selectedInstance?.running || this.loading.stop) return;
      this.instanceActionOpen = false;
      this.stopConfirmOpen = true;
    },
    async confirmStopInstance() {
      this.stopConfirmOpen = false;
      await this.stopInstance();
    },
    async createConversation(instanceId, silent = false, model = null) {
      const targetId = instanceId || this.selectedInstanceId;
      if (!targetId) return;
      this.loading.createConversation = true;
      try {
        const data = await this.api(`/api/instances/${targetId}/conversations`, {
          method: "POST",
          body: JSON.stringify({ model }),
        });
        const convId = data.conversation_id;
        this.conversationByInstance[targetId] = {
          id: convId,
          title: "会话",
          messages: [],
        };
        this.syncUrlState();
        this.events = [];
        if (!silent) this.toast("会话已重置");
        await this.scrollMessagePaneToBottom();
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.createConversation = false;
      }
    },
    async resetConversation() {
      if (!this.selectedInstanceId) return;
      await this.createConversation(this.selectedInstanceId, false, null);
    },
    async executeCommand(commandText, toastText = null) {
      if (!this.selectedInstance?.running) return;
      this.loading.sendMessage = true;
      try {
        const userText = commandText.trim();
        let conv = this.activeConversation;
        if (conv) {
          conv.messages.push({ role: "user", text: userText });
        }
        const data = await this.api(`/api/instances/${this.selectedInstance.id}/message`, {
          method: "POST",
          body: JSON.stringify({
            conversation_id: conv?.id || null,
            text: userText,
            timeout_sec: 90,
          }),
        });
        if (data.conversation_id) {
          conv = this.ensureConversationRecord(this.selectedInstance.id, data.conversation_id);
          this.syncUrlState();
        }
        if (conv) {
          conv.messages.push({ role: "assistant", text: data.assistant_text || "(无文本输出)" });
        }
        this.events = data.events || [];
        if (toastText) this.toast(toastText);
        await this.scrollMessagePaneToBottom();
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.sendMessage = false;
      }
    },
    async runNewCommand() {
      await this.executeCommand("/new", "会话已重置");
    },
    async runModelCommand() {
      this.modelPickerOpen = true;
    },
    async runHelpCommand() {
      await this.executeCommand("/help");
    },
    async openResumePicker() {
      if (!this.selectedInstance?.running) return;
      this.loading.list = true;
      try {
        const data = await this.api(
          `/api/instances/${this.selectedInstance.id}/conversations/recorded`,
          { method: "GET", headers: {} },
        );
        this.recordedConversations = data.items || [];
        this.resumePickerOpen = true;
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.list = false;
      }
    },
    closeResumePicker() {
      this.resumePickerOpen = false;
    },
    async resumeConversation(item) {
      if (!this.selectedInstance?.running) return;
      this.loading.sendMessage = true;
      try {
        const data = await this.api(
          `/api/instances/${this.selectedInstance.id}/conversations/resume`,
          {
            method: "POST",
            body: JSON.stringify({ conversation_id: item.conversation_id }),
          },
        );
        const conv = this.ensureConversationRecord(this.selectedInstance.id, data.conversation_id);
        this.syncUrlState();
        if (Array.isArray(data.initial_messages) && data.initial_messages.length > 0) {
          conv.messages = data.initial_messages;
        } else {
          conv.messages = [
            {
              role: "assistant",
              text: `已恢复会话：${data.conversation_id}`,
            },
          ];
        }
        this.events = [];
        this.resumePickerOpen = false;
        this.toast("会话已恢复");
        await this.scrollMessagePaneToBottom();
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.sendMessage = false;
      }
    },
    closeModelPicker() {
      this.modelPickerOpen = false;
      this.selectedModelOption = this.commonModels[0];
      this.customModelName = "";
    },
    async confirmModelSelection() {
      let model = this.selectedModelOption;
      if (model === "__custom__") {
        model = this.customModelName.trim();
      }
      if (!model) {
        this.toast("模型名不能为空", "err");
        return;
      }
      await this.executeCommand(`/model ${model}`, `模型已切换到 ${model}`);
      this.closeModelPicker();
    },
    async sendMessage() {
      if (!this.selectedInstance || !this.canSend) return;
      this.loading.sendMessage = true;
      this.streamStopRequested = false;
      this.streamAbortController = new AbortController();
      let attachedImages = [];
      let assistantMsg = null;
      try {
        const inputText = this.text.trim();
        const userText = this.buildPayloadText(inputText);
        const userDisplayText = this.buildDisplayUserText(inputText);
        attachedImages = [...this.pendingImages];
        let conv = this.activeConversation;
        let pushedUser = false;
        if (conv) {
          conv.messages.push({ role: "user", text: userDisplayText || "(图片)" });
          pushedUser = true;
        }
        this.text = "";
        this.pendingImages = [];
        this.events = [];
        if (conv && !pushedUser) {
          conv.messages.push({ role: "user", text: userDisplayText || "(图片)" });
        }
        // Do not show a "..." placeholder bubble while waiting for first streamed token.
        assistantMsg = { role: "assistant", text: "" };
        if (conv) {
          conv.messages.push(assistantMsg);
        }
        await this.scrollMessagePaneToBottom();

        await this.postSse(`/api/instances/${this.selectedInstance.id}/message/stream`, {
          conversation_id: conv?.id || null,
          text: userText,
          timeout_sec: 90,
        }, async (chunk) => {
          if (chunk.type === "start" && chunk.conversation_id) {
            conv = this.ensureConversationRecord(this.selectedInstance.id, chunk.conversation_id);
            this.syncUrlState();
            const last = conv.messages[conv.messages.length - 1];
            if (last !== assistantMsg) {
              assistantMsg = { role: "assistant", text: "" };
              conv.messages.push(assistantMsg);
            }
          } else if (chunk.type === "event" && chunk.event) {
            this.events.push(chunk.event);
            const inc = this.extractAssistantTextFromEvent(chunk.event);
            if (inc) {
              assistantMsg.text = inc;
            }
          } else if (chunk.type === "done") {
            if (chunk.conversation_id) {
              conv = this.ensureConversationRecord(this.selectedInstance.id, chunk.conversation_id);
              this.syncUrlState();
            }
            assistantMsg.text = chunk.assistant_text || assistantMsg.text || "(无文本输出)";
          } else if (chunk.type === "error") {
            throw new Error(chunk.detail || "stream failed");
          }
          await this.scrollMessagePaneToBottom();
        }, { signal: this.streamAbortController.signal });
      } catch (e) {
        const stoppedByUser = this.streamStopRequested || this.isAbortError(e);
        if (stoppedByUser) {
          if (assistantMsg && !assistantMsg.text) {
            assistantMsg.text = "(已停止)";
          }
          this.toast("已停止");
          return;
        }
        if (this.pendingImages.length === 0 && Array.isArray(attachedImages) && attachedImages.length > 0) {
          this.pendingImages = attachedImages;
        }
        this.toast(e.message, "err");
      } finally {
        this.loading.sendMessage = false;
        this.streamAbortController = null;
        this.streamStopRequested = false;
      }
    },
  },
  updated() {
    if (this.loading.sendMessage) {
      this.scrollMessagePaneToBottom(true);
    }
  },
  beforeUnmount() {
    document.removeEventListener("pointerdown", this.handleDocumentPointerDown);
  },
  async mounted() {
    document.addEventListener("pointerdown", this.handleDocumentPointerDown);
    await this.loadInstances();
  },
}).mount("#app");
