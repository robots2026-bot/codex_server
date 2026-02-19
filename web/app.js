const { createApp, nextTick } = Vue;

createApp({
  data() {
    return {
      instances: [],
      selectedInstanceId: null,
      conversationByInstance: {},
      text: "",
      events: [],
      settingsOpen: false,
      modelPickerOpen: false,
      resumePickerOpen: false,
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
      },
      notice: null,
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
      return !!this.selectedInstance?.running && !!raw;
    },
    prettyEvents() {
      return JSON.stringify(this.events, null, 2);
    },
  },
  methods: {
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
    async scrollMessagePaneToBottom() {
      await nextTick();
      const pane = this.$refs.messagePane;
      if (!pane) return;
      pane.scrollTop = pane.scrollHeight;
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
        if (!this.selectedInstanceId && this.instances.length > 0) {
          await this.selectInstance(this.instances[0].id);
        }
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.list = false;
      }
    },
    async selectInstance(id) {
      this.selectedInstanceId = id;
      this.events = [];
      this.text = "";
      await this.ensureDefaultConversation(id);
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
    async createInstance() {
      this.loading.createInstance = true;
      try {
        const payload = {
          id: this.form.id,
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
        this.toast("实例已创建");
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.createInstance = false;
      }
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
      try {
        const userText = this.text.trim();
        let conv = this.activeConversation;
        let pushedUser = false;
        if (conv) {
          conv.messages.push({ role: "user", text: userText });
          pushedUser = true;
        }
        this.text = "";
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
        }
        if (conv) {
          if (!pushedUser) {
            conv.messages.push({ role: "user", text: userText });
          }
          conv.messages.push({ role: "assistant", text: data.assistant_text || "(无文本输出)" });
        }
        this.events = data.events || [];
        await this.scrollMessagePaneToBottom();
      } catch (e) {
        this.toast(e.message, "err");
      } finally {
        this.loading.sendMessage = false;
      }
    },
  },
  async mounted() {
    await this.loadInstances();
  },
}).mount("#app");
