<template>
  <div class="h-full flex flex-col bg-theme">
    <div class="flex-1 overflow-y-auto p-6">
      <div class="max-w-2xl mx-auto space-y-5">
        <div class="flex items-center gap-3">
          <h2 class="text-lg font-semibold">⚙️ 设置</h2>
          <button class="btn-ghost text-xs ml-auto" @click="openShortcutHelp">查看快捷键 (F1)</button>
        </div>

        <!-- 外观 / 主题 -->
        <section class="glass rounded-lg p-5">
          <div class="flex items-center gap-3 mb-3">
            <h3 class="font-semibold flex items-center gap-2">🎨 主题</h3>
            <div class="ml-auto inline-flex items-center p-0.5 rounded-full border border-[var(--stroke-subtle)] bg-[var(--surface-subtle)]" role="group" aria-label="明暗模式">
              <button
                v-for="mode in MODE_OPTIONS"
                :key="mode.key"
                type="button"
                class="px-2.5 py-1 text-[12px] rounded-full transition-colors"
                :class="(s.colorMode || 'system') === mode.key
                  ? 'bg-[var(--accent-500)] text-white'
                  : 'text-[var(--text-secondary)] hover:text-[var(--text-primary)]'"
                :aria-pressed="(s.colorMode || 'system') === mode.key"
                @click="setColorMode(mode.key)"
              >{{ mode.label }}</button>
            </div>
          </div>
          <div class="grid grid-cols-3 gap-2.5">
            <button v-for="t in themes" :key="t.key"
                    @click="setTheme(t.key)"
                    @mouseenter="enterThemePreview(t.key)"
                    @mouseleave="leaveThemePreview()"
                    :class="['relative flex flex-col items-center gap-2 p-3 rounded-lg border-2 transition-all duration-200 text-sm overflow-visible',
                      s.theme === t.key ? 'shadow-card' : 'border-transparent hover:border-[var(--stroke-strong)]']"
                    :style="s.theme === t.key ? { borderColor: 'var(--accent-500)' } : {}">
              <!-- 渐变背景预览 -->
              <div class="absolute inset-0 opacity-30 rounded-lg" :style="{ background: t.gradient || '' }"></div>
              <!-- 主题色卡：Win11 风格用色样代替装饰 emoji -->
              <span class="w-9 h-9 rounded-full border border-[var(--stroke-strong)] shadow-sm relative z-10"
                    :style="{ background: t.accentColor || (t.colors && t.colors[0]) || 'var(--accent-500)' }"></span>
              <span class="text-xs font-medium relative z-10">{{ t.name }}</span>
              <!-- 色条 -->
              <div class="flex gap-0.5 h-1.5 w-full rounded-full overflow-hidden relative z-10">
                <div v-for="(c, ci) in t.colors" :key="ci" class="flex-1" :style="{ background: c }"></div>
              </div>
              <!-- 预览色块：accent-500 + 背景渐变 -->
              <div v-if="t.accentColor" class="flex gap-1 mt-0.5 relative z-10">
                <div class="w-3 h-3 rounded-full border border-white/50 shadow-sm" :style="{ background: t.accentColor }" :title="'accent-500: ' + t.accentColor"></div>
                <div class="w-3 h-3 rounded-full border border-white/50 shadow-sm" :style="{ background: t.bgGradient || t.gradient || '#f8fafc' }" title="背景色"></div>
              </div>
              <div v-if="s.theme === t.key" class="absolute -top-1 -right-1 w-5 h-5 rounded-full bg-accent flex items-center justify-center text-white text-[12px] shadow z-20">&#10003;</div>
            </button>
          </div>
        </section>

        <!-- 自定义强调色 -->
        <Transition name="fade">
          <section v-if="s.theme === 'custom'" class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🎨 自定义强调色</h3>
          <p class="text-xs text-slate-400 mb-3">选择一个自定义的强调色来替换默认主题色</p>
          <div class="flex items-center gap-3">
            <input type="color" v-model="s.customAccentColor" @input="onCustomColorChange" class="w-10 h-10 rounded-lg border border-slate-300 dark:border-slate-600 cursor-pointer bg-transparent" />
            <span class="text-sm text-slate-500 font-mono">{{ s.customAccentColor || '#6366f1' }}</span>
            <button v-if="s.customAccentColor" @click="resetCustomColor" class="btn-ghost text-xs">重置</button>
          </div>
          </section>
        </Transition>

        <!-- 默认浏览器 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🌐 默认浏览器</h3>
          <p class="text-xs text-slate-400 mb-3">双击书签时使用</p>
          <div class="grid grid-cols-2 gap-2 mb-3">
            <button v-for="b in browserOptions" :key="b.key"
                    @click="setBrowser(b.key)"
                    :class="['px-3 py-2.5 rounded-lg text-sm flex items-center gap-2 justify-center',
                    s.defaultBrowser.preset === b.key ? 'bg-accent text-white' : 'bg-slate-100 dark:bg-slate-700']">
              <span>{{ b.icon }}</span><span>{{ b.label }}</span>
            </button>
            <button @click="setBrowser('custom')"
                    :class="['col-span-2 px-3 py-2.5 rounded-lg text-sm flex items-center gap-2 justify-center',
                    s.defaultBrowser.preset === 'custom' ? 'bg-accent text-white' : 'bg-slate-100 dark:bg-slate-700']">
              ⚙️ 自定义路径
            </button>
          </div>
          <div v-if="s.defaultBrowser.preset === 'custom'" class="flex gap-2">
            <input v-model="s.defaultBrowser.path" @change="save" class="input text-sm flex-1" placeholder="C:\Program Files\...\browser.exe" />
            <button @click="pickBrowser" class="btn-ghost text-xs whitespace-nowrap">选择…</button>
          </div>
        </section>

        <!-- 预览缓存 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🖼️ 预览缓存</h3>
          <p class="text-xs text-slate-400 mb-3">超过上限时自动清理最久未访问的预览图片（保留文字元数据）</p>
          <div class="flex items-center gap-3 mb-2">
            <label class="text-sm text-slate-500 w-28">上限</label>
            <input v-model.number="s.previewCacheLimitMB" @change="save" type="range" min="50" max="2000" step="50" class="flex-1" />
            <span class="text-sm font-medium w-20 text-right">{{ s.previewCacheLimitMB }} MB</span>
          </div>
          <div class="flex items-center justify-between text-xs text-slate-500">
            <span>当前占用：{{ cacheMb ?? '…' }} MB</span>
            <button @click="enforceLimitNow" class="text-accent hover:underline">立即清理</button>
          </div>
        </section>

        <!-- GeoIP -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">📍 服务器定位</h3>
          <p class="text-xs text-slate-400 mb-3">
            在线查询使用 ipwho.is（主）与 ipinfo.io（备）双源，均走 HTTPS 与统一 SSRF 防护；WHOIS 优先 TCP 43，失败时自动走 RDAP HTTPS。
          </p>
          <div class="flex items-center gap-2 mb-3">
            <span class="text-sm w-16 text-slate-500 shrink-0">查询方式</span>
            <span class="flex-1 text-xs px-3 py-1.5 rounded bg-slate-100 dark:bg-slate-700 truncate">
              🌐 在线接口（受网络与代理设置影响）
            </span>
            <span class="text-xs px-2 py-1 rounded bg-amber-50 dark:bg-amber-900/20 text-amber-600 dark:text-amber-300 whitespace-nowrap">离线库暂未启用</span>
          </div>

          <label class="flex items-center gap-2 mt-2 text-sm cursor-pointer">
            <input type="checkbox" v-model="s.geoip.allowOnlineFallback" @change="save" class="w-4 h-4" />
            <span>允许在线查询</span>
          </label>
          <label class="flex items-center gap-2 mt-2 text-sm cursor-pointer">
            <input type="checkbox" v-model="s.whois.onlineFallback" @change="save" class="w-4 h-4" />
            <span>WHOIS 失败时使用 RDAP HTTPS 兜底</span>
          </label>
          <div class="text-xs text-slate-400 mt-2">关闭后不再发起地址解析 / RDAP 请求，已有定位与 WHOIS 数据保留。</div>
        </section>

        <!-- 自动化富化 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">⚡ 自动化检测与富化</h3>
          <p class="text-xs text-slate-400 mb-3">新增 / 导入后自动在后台补齐站点画像、校验与官方跳转、预览、服务器信息和分类，不阻塞界面。</p>
          <label class="flex items-center gap-2 text-sm cursor-pointer mb-2">
            <input type="checkbox" v-model="s.autoInspectOnStartup" @change="save" class="w-4 h-4" />
            <span>启动与切环境时自动补齐未检测书签</span>
          </label>
          <label class="flex items-center gap-2 text-sm cursor-pointer mb-2">
            <input type="checkbox" v-model="s.autoInspectOnSelect" @change="save" class="w-4 h-4" />
            <span>点击未检测书签时自动请求站点信息</span>
          </label>
          <label class="flex items-center gap-2 text-sm cursor-pointer mb-2">
            <input type="checkbox" v-model="s.autoEnrichOnAdd" @change="save" class="w-4 h-4" />
            <span>新增书签后自动富化</span>
          </label>
          <label class="flex items-center gap-2 text-sm cursor-pointer mb-2">
            <input type="checkbox" v-model="s.autoEnrichOnImport" @change="save" class="w-4 h-4" />
            <span>导入完成后自动富化本次新增书签</span>
          </label>
          <label class="flex items-center gap-2 text-sm cursor-pointer mb-2">
            <input type="checkbox" v-model="s.autoClassifyOnAdd" @change="save" class="w-4 h-4" />
            <span>新增 / 导入时自动分类未分类书签</span>
          </label>
          <label class="flex items-center gap-2 text-sm cursor-pointer mb-2">
            <input type="checkbox" v-model="s.autoPreview" @change="save" class="w-4 h-4" />
            <span>卡片按需自动生成预览</span>
          </label>
          <label class="flex items-center gap-2 text-sm cursor-pointer">
            <input type="checkbox" v-model="s.hoverPreview" @change="save" class="w-4 h-4" />
            <span>列表 / 表格悬停自动预览</span>
          </label>
        </section>

        <!-- 站点安全与威胁情报 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🛡️ 站点安全与威胁情报</h3>
          <p class="text-xs text-slate-400 mb-3">
            本地离线威胁库用于识别钓鱼 / 恶意链接；云查询仅在启用并保存对应 API Key 后生效。所有风险结论仅做纯文本展示，不执行任何远程内容。
          </p>
          <div class="space-y-2">
            <label class="flex items-center gap-2 text-sm cursor-pointer">
              <input type="checkbox" v-model="s.security.enabled" @change="save" class="w-4 h-4" />
              <span>启用站点安全检测</span>
            </label>
            <label class="flex items-center gap-2 text-sm cursor-pointer" :class="!s.security.enabled ? 'opacity-50' : ''">
              <input type="checkbox" v-model="s.security.blockOnOpen" @change="save" class="w-4 h-4" :disabled="!s.security.enabled" />
              <span>打开高危链接前拦截并确认</span>
            </label>
            <label class="flex items-center gap-2 text-sm cursor-pointer" :class="!s.security.enabled ? 'opacity-50' : ''">
              <input type="checkbox" v-model="s.security.warnOnCaution" @change="save" class="w-4 h-4" :disabled="!s.security.enabled" />
              <span>存在安全疑点时也弹出提醒</span>
            </label>
            <label class="flex items-center gap-2 text-sm cursor-pointer" :class="!s.security.enabled ? 'opacity-50' : ''">
              <input
                type="checkbox"
                v-model="s.security.enableLocalFeeds"
                @change="save"
                class="w-4 h-4"
                :disabled="!s.security.enabled"
              />
              <span>启用本地离线威胁库（URLhaus / OpenPhish / Phishing Army）</span>
            </label>
          </div>

          <!-- 本地威胁库状态 -->
          <div class="mt-3 rounded-lg bg-[var(--surface-subtle)] border border-[var(--stroke-subtle)] p-3">
            <div class="flex items-center gap-2 text-sm">
              <span class="font-medium">本地威胁库</span>
              <span class="ml-auto text-[12px] text-[var(--text-tertiary)]">{{ feedStatusLabel }}</span>
            </div>
            <div class="mt-1.5 flex flex-wrap gap-x-4 gap-y-1 text-[12px] text-[var(--text-tertiary)]">
              <span>恶意 URL {{ feedStatus.totalUrls }}</span>
              <span>恶意主机 {{ feedStatus.malwareHosts }}</span>
              <span>钓鱼主机 {{ feedStatus.phishingHosts }}</span>
            </div>
            <div v-if="feedStatus.sources.length" class="mt-2 space-y-1">
              <div v-for="src in feedStatus.sources" :key="src.name" class="flex items-center gap-2 text-[12px]">
                <span class="flex-1 min-w-0 truncate">{{ src.name }}</span>
                <span class="shrink-0 text-[var(--text-tertiary)]">{{ src.count }} 条</span>
                <span v-if="src.error" class="shrink-0 max-w-[46%] truncate text-amber-500" :title="src.error">{{ src.error }}</span>
              </div>
            </div>
            <div class="mt-2.5 flex flex-wrap gap-2">
              <button
                class="btn-ghost text-xs"
                :disabled="feedSyncing || !s.security.enabled"
                :title="!s.security.enabled ? '请先启用站点安全检测' : ''"
                @click="syncFeeds"
              >
                {{ feedSyncing ? '同步中…' : '立即同步威胁库' }}
              </button>
              <button class="btn-ghost text-xs" @click="loadFeedStatus">刷新状态</button>
            </div>
          </div>

          <!-- 云查 API Key -->
          <div class="mt-3 space-y-2.5">
            <div :class="!s.security.enabled ? 'opacity-50' : ''">
              <label class="flex items-center gap-2 text-sm cursor-pointer">
                <input
                  type="checkbox"
                  v-model="s.security.enableSafeBrowsing"
                  @change="save"
                  class="w-4 h-4"
                  :disabled="!s.security.enabled"
                />
                <span>Google Safe Browsing 云查询</span>
                <span v-if="s.security.hasSafeBrowsingKey" class="text-[11px] px-1.5 py-0.5 rounded-full bg-[var(--status-ok-bg)] text-[var(--status-ok)]">已保存 Key</span>
              </label>
              <div v-if="s.security.enableSafeBrowsing" class="mt-1.5 flex items-center gap-2 pl-6">
                <input
                  v-model="securityKeys.safeBrowsing"
                  type="password"
                  class="input text-sm flex-1"
                  autocomplete="off"
                  :disabled="!s.security.enabled || securityKeysSaving"
                  :placeholder="s.security.hasSafeBrowsingKey ? '已保存 Key（留空则沿用）' : '粘贴 Safe Browsing API Key'"
                />
                <button
                  v-if="securityKeys.safeBrowsing.trim()"
                  class="btn-accent text-xs whitespace-nowrap"
                  :disabled="securityKeysSaving || !s.security.enabled"
                  @click="saveSecurityKeys"
                >保存 Key</button>
                <button
                  v-if="s.security.hasSafeBrowsingKey"
                  class="btn-ghost text-xs text-red-400 whitespace-nowrap"
                  :disabled="securityKeysSaving || !s.security.enabled"
                  @click="clearSecurityKey('safeBrowsing')"
                >清除</button>
              </div>
            </div>
            <div :class="!s.security.enabled ? 'opacity-50' : ''">
              <label class="flex items-center gap-2 text-sm cursor-pointer">
                <input
                  type="checkbox"
                  v-model="s.security.enableVirusTotal"
                  @change="save"
                  class="w-4 h-4"
                  :disabled="!s.security.enabled"
                />
                <span>VirusTotal 云查询</span>
                <span v-if="s.security.hasVirusTotalKey" class="text-[11px] px-1.5 py-0.5 rounded-full bg-[var(--status-ok-bg)] text-[var(--status-ok)]">已保存 Key</span>
              </label>
              <div v-if="s.security.enableVirusTotal" class="mt-1.5 flex items-center gap-2 pl-6">
                <input
                  v-model="securityKeys.virusTotal"
                  type="password"
                  class="input text-sm flex-1"
                  autocomplete="off"
                  :disabled="!s.security.enabled || securityKeysSaving"
                  :placeholder="s.security.hasVirusTotalKey ? '已保存 Key（留空则沿用）' : '粘贴 VirusTotal API Key'"
                />
                <button
                  v-if="securityKeys.virusTotal.trim()"
                  class="btn-accent text-xs whitespace-nowrap"
                  :disabled="securityKeysSaving || !s.security.enabled"
                  @click="saveSecurityKeys"
                >保存 Key</button>
                <button
                  v-if="s.security.hasVirusTotalKey"
                  class="btn-ghost text-xs text-red-400 whitespace-nowrap"
                  :disabled="securityKeysSaving || !s.security.enabled"
                  @click="clearSecurityKey('virusTotal')"
                >清除</button>
              </div>
            </div>
            <p class="text-[12px] text-[var(--text-tertiary)]">API Key 经系统凭据加密后保存在本地数据库，界面只显示「已保存」状态，不会回传明文。</p>
          </div>

          <!-- 信任域名白名单 -->
          <div class="mt-4 pt-3 border-t border-[var(--stroke-subtle)]">
            <div class="flex items-center gap-2 mb-2">
              <span class="text-sm font-medium">信任域名白名单</span>
              <span class="text-[11px] text-[var(--text-tertiary)]">{{ (s.security.trustedDomains || []).length }} 个</span>
            </div>
            <p class="text-[12px] text-[var(--text-tertiary)] mb-2">命中的域名不再弹出风险拦截，风险报告仍保留在检视栏供回看。</p>
            <div class="flex gap-2 mb-2">
              <input
                v-model="newTrustedDomain"
                class="input text-sm flex-1"
                placeholder="example.com 或 *.example.com"
                @keydown.enter.prevent="addTrustedDomain"
              />
              <button class="btn-ghost text-xs whitespace-nowrap" @click="addTrustedDomain">添加</button>
            </div>
            <div v-if="!(s.security.trustedDomains || []).length" class="text-[12px] text-[var(--text-tertiary)] py-1">暂无信任域名。</div>
            <div v-else class="space-y-1 max-h-40 overflow-y-auto">
              <div
                v-for="(domain, idx) in (s.security.trustedDomains || [])"
                :key="domain + '-' + idx"
                class="flex items-center gap-2 px-2.5 py-1.5 rounded-lg bg-[var(--surface-subtle)]"
              >
                <span class="flex-1 min-w-0 truncate font-mono text-[12px]">{{ domain }}</span>
                <button class="text-xs text-red-400 hover:text-red-600" @click="removeTrustedDomain(idx)">移除</button>
              </div>
            </div>
          </div>
        </section>

        <!-- 代理 -->
        <section id="settings-proxy" class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🔗 代理</h3>
          <p class="text-xs text-slate-400 mb-3">代理用于书签校验、更新检查与更新包下载；修改后点击「保存代理」才会重新建立连接。</p>
          <label class="flex items-center gap-2 text-sm cursor-pointer mb-3">
            <input type="checkbox" v-model="proxyForm.enabled" @change="onProxyToggle" class="w-4 h-4" />
            <span>启用代理</span>
          </label>
          <div v-if="proxyForm.enabled" class="grid grid-cols-4 gap-2">
            <input v-model="proxyForm.host" class="input text-sm col-span-2" placeholder="代理地址 (127.0.0.1)" />
            <input v-model="proxyForm.port" class="input text-sm" placeholder="端口 (8080)" />
            <select v-model="proxyForm.type" class="input text-sm">
              <option value="http">HTTP</option>
              <option value="socks5">SOCKS5</option>
            </select>
            <input v-model="proxyForm.username" class="input text-sm col-span-2" placeholder="用户名（可选）" />
            <input
              v-model="proxyForm.password"
              type="password"
              class="input text-sm col-span-2"
              :placeholder="s.proxy.hasPassword ? '已保存密码（留空则沿用）' : '密码（可选）'"
            />
          </div>
          <!-- 保存按钮必须始终可见：取消勾选后也要能持久化「关闭代理」 -->
          <div class="mt-3 flex flex-wrap items-center gap-2">
            <button class="btn-accent text-xs" @click="saveProxy">保存代理</button>
            <template v-if="proxyForm.enabled">
              <button class="btn-ghost text-xs" @click="autoDetectProxy">🔍 自动检测本机代理</button>
              <button v-if="s.proxy.hasPassword" class="btn-ghost text-xs text-red-400" @click="clearProxyPassword">清空密码</button>
              <span v-if="s.proxy.hasPassword" class="text-[12px] text-slate-400">已保存密码</span>
            </template>
          </div>
          <span v-if="proxyMsg" class="text-[12px] text-slate-400">{{ proxyMsg }}</span>
        </section>

        <!-- 定期复检 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🩺 定期复检</h3>
          <p class="text-xs text-slate-400 mb-3">从未检测、缺少站点画像或超过复检周期的书签，会在启动 / 切环境后的空闲期自动补齐。</p>
          <div class="flex items-center gap-3">
            <label class="text-sm text-slate-500 w-28">复检周期</label>
            <select v-model.number="s.autoValidate.intervalDays" @change="save" class="input text-sm w-auto">
              <option :value="1">每天</option><option :value="3">每 3 天</option>
              <option :value="7">每周</option><option :value="30">每月</option>
            </select>
          </div>
        </section>

        <!-- 数据根目录（应用级存储路径） -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">💾 数据目录（应用存储根路径）</h3>
          <p class="text-xs text-slate-400 mb-3">
            环境管理（独立书签库）请在侧栏顶部的「书签环境」切换；此处仅用于更改整个应用数据存放的磁盘根路径，切换后立即重新加载，无需重启应用。
          </p>
          <div class="space-y-2 mb-3">
            <div class="flex items-center gap-2 text-sm">
              <span class="text-slate-500 w-24 shrink-0">当前目录</span>
              <span class="flex-1 text-xs font-mono truncate px-3 py-1.5 rounded bg-slate-100 dark:bg-slate-700">{{ dataDirInfo.current || '加载中…' }}</span>
            </div>
            <div class="flex flex-wrap gap-2">
              <button @click="changeDataDir" class="btn-ghost text-xs">📁 更改目录</button>
              <button v-if="dataDirInfo.current !== dataDirInfo.default" @click="resetDataDir" class="btn-ghost text-xs">🔄 恢复默认</button>
              <button @click="openDataDir" class="btn-ghost text-xs">📂 打开数据目录</button>
              <button @click="openBackupDir" class="btn-ghost text-xs">🗂️ 打开备份目录</button>
            </div>
          </div>
          <div class="flex gap-2 mb-3 pt-2 border-t border-[var(--stroke-subtle)]">
            <button @click="addWorkspace" class="btn-ghost text-xs">＋ 添加数据根目录</button>
          </div>
          <div v-if="(s.workspaces || []).length === 0" class="text-xs text-slate-400 py-2">暂无其他数据根目录，点击上方按钮添加</div>
          <div v-else class="space-y-1.5">
            <div v-for="(ws, idx) in s.workspaces" :key="idx"
                 :class="['flex items-center gap-2 px-3 py-2 rounded-lg text-sm', s.currentWorkspace === ws.dir ? 'bg-accent/10 border border-accent/30' : 'bg-slate-50 dark:bg-slate-700/50']">
              <span class="flex-1 min-w-0">
                <span class="font-medium">{{ ws.name }}</span>
                <span class="text-xs text-slate-400 ml-2 font-mono truncate">{{ ws.dir }}</span>
                <span v-if="s.currentWorkspace === ws.dir" class="text-[12px] text-accent ml-1">当前</span>
              </span>
              <button v-if="s.currentWorkspace !== ws.dir" @click="switchWorkspace(ws.dir)" class="text-xs text-accent hover:underline">切换</button>
              <button v-else class="text-xs text-slate-400 cursor-default">使用中</button>
              <button v-if="s.currentWorkspace !== ws.dir" @click="deleteWorkspace(idx)" class="text-xs text-red-400 hover:text-red-600">删除</button>
            </div>
          </div>
        </section>

        <!-- 自动备份 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">📦 自动备份</h3>
          <div class="space-y-2 mb-3">
            <div class="flex items-center gap-2 text-sm">
              <label class="flex items-center gap-2 cursor-pointer">
                <input type="checkbox" v-model="s.backup.enabled" @change="saveBackupSettings" class="rounded" />
                <span>启用自动备份</span>
              </label>
            </div>
            <div class="flex items-center gap-2 text-sm">
              <span class="text-slate-500 w-24 shrink-0">备份间隔</span>
              <select v-model.number="s.backup.intervalMinutes" @change="saveBackupSettings" class="input w-auto text-xs" :disabled="!s.backup.enabled">
                <option :value="30">30 分钟</option>
                <option :value="60">1 小时</option>
                <option :value="120">2 小时</option>
                <option :value="360">6 小时</option>
                <option :value="1440">每天</option>
              </select>
            </div>
            <div class="flex gap-2">
              <button @click="manualBackup" class="btn-ghost text-xs" :disabled="backupSaving">💾 立即备份</button>
              <button v-if="s.backup.enabled" @click="stopBackup" class="btn-ghost text-xs">⏹️ 停止自动备份</button>
            </div>
            <div v-if="backupList.length > 0" class="mt-2">
              <p class="text-xs text-slate-400 mb-1">历史备份（最多保留 30 个）</p>
              <div class="max-h-32 overflow-y-auto text-xs space-y-0.5">
                <div v-for="b in backupList.slice(0, 10)" :key="b.filename" class="flex justify-between px-2 py-1 rounded hover:bg-slate-50 dark:hover:bg-slate-700/50">
                  <span class="font-mono">{{ b.filename.replace('bookmark-backup-', '').replace('.json', '') }}</span>
                  <span class="text-slate-400">{{ (b.size / 1024).toFixed(1) }} KB</span>
                </div>
              </div>
            </div>
          </div>
          <p class="text-xs text-slate-400">自动备份保存在数据目录的 `backups/` 子文件夹中。</p>
        </section>

        <!-- 数据导入与导出 -->
        <section id="settings-io" class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🔁 数据导入与导出</h3>
          <p class="text-xs text-slate-400 mb-3">
            导入浏览器 HTML 书签、批量粘贴链接，或从导出中心按范围 / 格式导出当前数据。
          </p>
          <div class="flex flex-wrap gap-2">
            <button class="btn-ghost text-xs" @click="importWizard.openBrowserImport()">从浏览器一键导入</button>
            <button class="btn-ghost text-xs" @click="importWizard.importHtml()">导入浏览器书签（HTML）</button>
            <button class="btn-ghost text-xs" @click="importWizard.openBatchUrls()">批量粘贴 URL</button>
            <button
              class="btn-ghost text-xs"
              @click="overlay.open('browserSync', {
                initialTab: 'export',
                scope: 'all',
                totalCount: useBookmarksStore().bookmarks.filter((b) => !b.recycled).length
              })"
            >
              导出到常用浏览器
            </button>
            <button class="btn-ghost text-xs" @click="exporter.openExportDialog({ scope: 'all' })">打开导出中心</button>
          </div>
        </section>

        <!-- 应用锁定 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🔐 应用锁定</h3>
          <p class="text-xs text-slate-400 mb-3">设置主密码后，每次启动应用需输入密码才能进入。密码使用 PBKDF2+SHA-256 加密存储。</p>
          <div class="space-y-3">
            <label class="flex items-center gap-2 text-sm cursor-pointer">
              <input type="checkbox" v-model="s.lockEnabled" @change="save" class="w-4 h-4" />
              <span>启用应用锁定</span>
            </label>
            <p v-if="s.lockEnabled && !s.lockPassword" class="text-xs text-amber-500">
              尚未设置主密码，锁定不会生效；请在下方输入并确认密码后点击「设置密码」。
            </p>
            <div v-if="s.lockEnabled" class="space-y-2">
              <div class="flex items-center gap-2">
                <span class="text-sm text-slate-500 w-24 shrink-0">新密码</span>
                <input v-model="lockPasswordInput" type="password" class="input text-sm flex-1" placeholder="输入新密码" />
              </div>
              <div class="flex items-center gap-2">
                <span class="text-sm text-slate-500 w-24 shrink-0">确认密码</span>
                <input v-model="lockPasswordConfirm" type="password" class="input text-sm flex-1" placeholder="再次输入密码" />
              </div>
              <div class="flex gap-2">
                <button @click="setLockPassword" class="btn-accent text-xs" :disabled="lockSaving">
                  {{ s.lockPassword ? '更新密码' : '设置密码' }}
                </button>
                <button v-if="s.lockPassword" @click="clearLockPassword" class="btn-ghost text-xs text-red-400" :disabled="lockSaving">禁用锁定</button>
              </div>
              <div v-if="lockMsg" :class="['text-xs', lockMsgType === 'error' ? 'text-red-400' : 'text-green-500']">{{ lockMsg }}</div>
            </div>
          </div>
        </section>

        <!-- 关于 / 版本更新 -->
        <section class="glass rounded-lg p-5">
          <h3 class="font-semibold mb-3 flex items-center gap-2">🔄 关于与更新</h3>
          <div class="space-y-3">
            <div class="flex items-center justify-between">
              <div class="flex items-center gap-2 text-sm">
                <span class="text-slate-500">当前版本</span>
                <span class="font-mono font-medium px-2 py-0.5 rounded bg-slate-100 dark:bg-slate-700">v{{ appVersion }}</span>
                <span v-if="buildMode" class="text-[12px] text-slate-400 px-1.5 py-0.5 rounded bg-slate-100 dark:bg-slate-700">{{ buildMode }}</span>
              </div>
              <button @click="checkUpdate" :disabled="checkingUpdate"
                      class="btn-accent text-xs px-4 py-2">
                {{ checkingUpdate ? '⏳ 检查中…' : '🔄 检查更新' }}
              </button>
            </div>

            <!-- 更新状态摘要 -->
            <Transition name="fade">
              <div v-if="updateSummary" :class="['flex items-center gap-2 text-sm px-3 py-2 rounded-lg', updateSummaryClass]">
                <span>{{ updateSummary.icon }}</span>
                <span>{{ updateSummary.text }}</span>
                <button v-if="updateSummary.action" @click="onUpdateAction" class="text-xs text-accent hover:underline ml-auto">{{ updateSummary.action }}</button>
              </div>
            </Transition>

            <!-- 自动检查 -->
            <label class="flex items-center gap-2 text-sm cursor-pointer pt-1 border-t border-slate-200/50 dark:border-slate-700/50">
              <input type="checkbox" v-model="s.updater.autoCheck" @change="save" class="w-4 h-4" />
              <span>启动时自动检查更新</span>
            </label>

            <div class="text-xs text-slate-400">
              更新通过 GitHub Releases 分发。
              <a href="#" @click.prevent="openReleases" class="text-accent hover:underline">查看所有版本</a>
            </div>
          </div>
        </section>

      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, onMounted, onUnmounted, computed, nextTick } from 'vue'
import { useRoute } from 'vue-router'
import { useOverlay } from '../composables/useOverlay.js'
import { useConfirm } from '../composables/useConfirm.js'
import { SHORTCUT_REGISTRY } from '../composables/useKeyboardShortcuts.js'
import { useSettingsStore, THEME_PRESETS } from '../stores/settings.js'
import { useBookmarksStore, clearBootCaches } from '../stores/bookmarks.js'
import { useCategoriesStore } from '../stores/categories.js'
import { useVaultStore } from '../stores/vault.js'
import { useJobsStore } from '../stores/jobs.js'
import { useWorkspaceStore } from '../stores/workspace.js'
import { useProxySettings } from '../composables/useProxySettings.js'
import { useSecurityKeys } from '../composables/useSecurityKeys.js'
import { useImportWizard } from '../composables/useImportWizard.js'
import { useExport } from '../composables/useExport.js'
import { resetEnrichmentRuntime } from '../composables/useEnrichment.js'

const store = useSettingsStore()
const overlay = useOverlay()
const confirmAction = useConfirm()
const importWizard = useImportWizard()
const exporter = useExport()
const route = useRoute()
// 用 computed 持有设置：store.load/save 会整体替换 settings.value，
// 直接缓存对象引用会在首次保存后失活。
const s = computed(() => store.settings)
const cacheMb = ref(null)
const dataDirInfo = ref({ current: '', default: '' })
const { proxyForm, proxyMsg, syncProxyForm, saveProxy, onProxyToggle, clearProxyPassword } =
  useProxySettings(store)
const backupSaving = ref(false)
const backupList = ref([])

// ---- 站点安全与威胁情报 ----
const { keys: securityKeys, saving: securityKeysSaving, saveKeys: saveSecurityKeys, clearKey: clearSecurityKey } =
  useSecurityKeys(store)
const newTrustedDomain = ref('')
const feedSyncing = ref(false)
const feedStatus = ref({
  updatedAt: 0,
  stale: false,
  refreshing: false,
  totalUrls: 0,
  malwareHosts: 0,
  phishingHosts: 0,
  sources: []
})

const feedStatusLabel = computed(() => {
  const st = feedStatus.value
  if (st.refreshing) return '同步中…'
  if (!st.updatedAt) return '尚未同步'
  const time = new Date(st.updatedAt).toLocaleString('zh-CN', { hour12: false })
  return `${st.stale ? '已过期' : '已就绪'} · ${time}`
})

function securitySection() {
  return s.value.security && typeof s.value.security === 'object' ? s.value.security : {}
}

async function loadFeedStatus() {
  try {
    const result = await window.api.invoke('security:feedStatus')
    if (result && typeof result === 'object') {
      feedStatus.value = {
        ...feedStatus.value,
        ...result,
        sources: Array.isArray(result.sources) ? result.sources : []
      }
    }
  } catch {
    /* 演示模式或后端暂不可用 */
  }
}

async function syncFeeds() {
  if (feedSyncing.value) return
  feedSyncing.value = true
  try {
    const result = await window.api.invoke('security:syncFeeds')
    if (!result || typeof result !== 'object') {
      window.$toast?.('威胁库同步返回异常', 'warn')
      return
    }
    feedStatus.value = {
      ...feedStatus.value,
      ...result,
      sources: Array.isArray(result.sources) ? result.sources : []
    }
    // 明确区分四种结果，绝不把失败 / 后台进行中显示成绿色成功
    if (result.error) {
      window.$toast?.(`威胁库同步失败: ${result.error}`, 'error')
      return
    }
    if (result.refreshing) {
      window.$toast?.('后台正在同步威胁库，请稍候', 'info')
      return
    }
    const sources = feedStatus.value.sources
    if (sources.length && sources.every((source) => source?.error)) {
      window.$toast?.('威胁库同步失败（请检查网络或代理设置）', 'warn')
      return
    }
    const total =
      (result.totalUrls ?? 0) +
      (result.malwareHosts ?? 0) +
      (result.phishingHosts ?? 0)
    window.$toast?.(`威胁库已同步（${total} 条）`, 'success')
  } catch (error) {
    window.$toast?.(`威胁库同步失败: ${error?.message || error}`, 'error')
  } finally {
    feedSyncing.value = false
  }
}

async function saveSecurity(patch = {}) {
  const security = { ...securitySection(), ...patch }
  return store.save({ security })
}

/** 白名单归一化：接受 example.com、*.example.com 或完整 URL */
function normalizeTrustedDomain(raw) {
  let value = String(raw || '').trim().toLowerCase()
  if (!value) return ''
  if (value.includes('://')) {
    try {
      value = new URL(value).hostname
    } catch {
      return ''
    }
  }
  value = value.replace(/^\*\./, '').replace(/\.$/, '').split('/')[0].split(':')[0]
  value = value.replace(/^www\./, '')
  if (!value || !/^[a-z0-9.-]+\.[a-z]{2,}$/.test(value)) return ''
  return value
}

async function addTrustedDomain() {
  const domain = normalizeTrustedDomain(newTrustedDomain.value)
  if (!domain) {
    window.$toast?.('请输入有效域名，如 example.com', 'warn')
    return
  }
  const existing = Array.isArray(securitySection().trustedDomains)
    ? securitySection().trustedDomains
    : []
  if (existing.includes(domain)) {
    window.$toast?.('该域名已在白名单中', 'info')
    return
  }
  const ok = await saveSecurity({ trustedDomains: [...existing, domain] })
  if (!ok) return
  newTrustedDomain.value = ''
  window.$toast?.('已加入信任域名白名单', 'success')
}

async function removeTrustedDomain(index) {
  const existing = Array.isArray(securitySection().trustedDomains)
    ? [...securitySection().trustedDomains]
    : []
  if (index < 0 || index >= existing.length) return
  existing.splice(index, 1)
  const ok = await saveSecurity({ trustedDomains: existing })
  if (!ok) return
  window.$toast?.('已从白名单移除', 'info')
}

// 更新检查进行中
const checkingUpdate = ref(false)

// ---- 版本更新状态 ----
const appVersion = ref('…')
const buildMode = ref('')
const updaterState = ref({ state: 'idle', latestVersion: '', message: '' })

// 更新状态摘要（与 Rust updater:check 契约一致：available / latest / error）
const updateSummary = computed(() => {
  const st = updaterState.value
  if (st.state === 'available') {
    const version = st.latestVersion ? `v${String(st.latestVersion).replace(/^v/i, '')}` : '新版本'
    return { icon: '✨', text: `发现${version}（当前 v${appVersion.value}）`, action: '打开发布页', actionType: 'release', class: 'bg-blue-50 dark:bg-blue-900/20 text-blue-600 dark:text-blue-300' }
  }
  if (st.state === 'latest') {
    return { icon: '✅', text: '当前已是最新版本', class: 'bg-green-50 dark:bg-green-900/20 text-green-600 dark:text-green-300' }
  }
  if (st.state === 'error') {
    return { icon: '⚠️', text: st.message || '检查更新失败', action: '重试', actionType: 'retry', class: 'bg-amber-50 dark:bg-amber-900/20 text-amber-600 dark:text-amber-300' }
  }
  return null
})
const updateSummaryClass = computed(() => updateSummary.value?.class || '')

function onUpdateAction() {
  if (updateSummary.value?.actionType === 'release') openReleases()
  else if (updateSummary.value?.actionType === 'retry') checkUpdate()
}

const lockPasswordInput = ref('')
const lockPasswordConfirm = ref('')
const lockSaving = ref(false)
const lockMsg = ref('')
const lockMsgType = ref('')

const previewTheme = ref('')

/** 明暗基底分段：与配色预设独立组合 */
const MODE_OPTIONS = [
  { key: 'system', label: '跟随系统' },
  { key: 'light', label: '浅色' },
  { key: 'dark', label: '暗色' }
]

const themes = computed(() =>
  THEME_PRESETS.map((t) => ({
    ...t,
    accentColor:
      t.key === 'custom'
        ? s.value.customAccentColor || t.accent?.[500] || '#6366f1'
        : t.accent?.[500] || '#6366f1',
    bgGradient: t.gradientLight || '',
    gradient: t.swatch ? `linear-gradient(135deg, ${t.swatch[0]}, ${t.swatch[1]}, ${t.swatch[2]})` : '',
    colors: t.swatch || ['#e2e8f0', '#cbd5e1', '#94a3b8']
  }))
)

const browserOptions = ref([
  { key: 'system', icon: '🌐', label: '系统默认' },
  { key: 'chrome', icon: '🔵', label: 'Chrome' },
  { key: 'edge', icon: '🟢', label: 'Edge' },
  { key: 'firefox', icon: '🦊', label: 'Firefox' }
])

// 自动备份：保存设置即可，后端会按配置自动调度，无需再次手动启动
async function saveBackupSettings() {
  // 这里由 v-model 直接改内存，必须走无参 save()：
  // 传 `{ backup: {...s.value.backup} }` 时 patch 已是新值，prev 与它同源，
  // 保存失败根本回滚不回去（只有 lastPersisted 快照才是真正的前值）。
  if (!(await store.save())) return
  window.$toast(s.value.backup.enabled ? '自动备份已开启' : '自动备份已关闭', 'success')
}

async function manualBackup() {
  backupSaving.value = true
  const r = await window.api.invoke('backup:create')
  backupSaving.value = false
  if (r && r.ok) {
    window.$toast('备份成功: ' + r.filename, 'success')
    await loadBackupList()
  } else {
    window.$toast('备份失败: ' + (r?.error || ''), 'error')
  }
}

async function stopBackup() {
  await window.api.invoke('backup:stop')
  // 不就地改 s.value.backup：构造新对象交给 save，
  // 否则保存失败时 prev 与当前值共享同一嵌套对象，回滚形同虚设
  if (!(await store.save({ backup: { ...s.value.backup, enabled: false } }))) return
  window.$toast('已停止自动备份', 'info')
}

async function loadBackupList() {
  const list = await window.api.invoke('backup:list')
  backupList.value = Array.isArray(list) ? list : []
}

onMounted(async () => {
  await refreshCache()
  loadFeedStatus()
  dataDirInfo.value = await window.api.invoke('dataDir:get')
  await loadBackupList()
  syncProxyForm()
  // 获取当前版本信息
  try {
    const vInfo = await window.api.invoke('updater:version')
    appVersion.value = vInfo.version || '1.0.0'
    if (vInfo.isPortable) buildMode.value = 'Portable'
    else if (!vInfo.isPackaged) buildMode.value = 'Dev'
    else if (vInfo.canAutoUpdate) buildMode.value = 'Installed'
  } catch { appVersion.value = '1.0.0' }
  // 从工作台「代理设置」按钮跳转过来时，直接滚动到代理分组
  try {
    if (route?.query?.section === 'proxy') {
      await nextTick()
      document.getElementById('settings-proxy')?.scrollIntoView({ behavior: 'smooth', block: 'start' })
    }
  } catch {
    /* 无路由信息时忽略 */
  }
})

onUnmounted(() => {
  // 悬停预览过的主题会在 :root 留下内联 --accent-*，离开设置页必须还原
  leaveThemePreview()
})

async function openDataDir() {
  const r = await window.api.invoke('app:openDataDir')
  if (r?.error) window.$toast?.(r.error, 'error')
}

async function openBackupDir() {
  const r = await window.api.invoke('app:openBackupDir')
  if (r?.error) window.$toast?.(r.error, 'error')
}

function openShortcutHelp() {
  overlay.open('shortcutHelp', {
    items: SHORTCUT_REGISTRY.map((item) => ({ keys: item.keys, label: item.label }))
  })
}

async function refreshCache() {
  const r = await window.api.invoke('preview:cacheSize')
  cacheMb.value = r.mb
}

async function save() { await store.save() }

async function setColorMode(mode) {
  // 实现收敛到 store：顶栏切过暗色后 theme 被锁定，必须同步改写才能实时生效
  await store.setColorMode(mode)
}

function enterThemePreview(key) {
  previewTheme.value = key
  const preset = THEME_PRESETS.find(t => t.key === key)
  if (!preset || !preset.accent) return
  const root = document.documentElement
  const dark = store.isDark
  if (key === 'custom' && s.value.customAccentColor) {
    root.style.setProperty('--accent-500', s.value.customAccentColor)
    root.style.setProperty('--accent-400', s.value.customAccentColor)
    root.style.setProperty('--accent-600', s.value.customAccentColor)
    // 暗色下保持半透明底纹，避免刺眼的实色浅底
    root.style.setProperty('--accent-50', s.value.customAccentColor + (dark ? '29' : '14'))
  } else {
    root.style.setProperty('--accent-500', preset.accent[500])
    root.style.setProperty('--accent-400', preset.accent[400])
    root.style.setProperty('--accent-600', preset.accent[600])
    root.style.setProperty('--accent-50', dark ? preset.accent[500] + '29' : preset.accent[50])
  }
}

function leaveThemePreview() {
  previewTheme.value = ''
  store.applyTheme()
}

async function setTheme(key) {
  const patch = { theme: key }
  // 明暗主题同步 colorMode；彩色 / 自定义预设保留用户当前的明暗基底
  if (key === 'light' || key === 'dark' || key === 'system') patch.colorMode = key
  const ok = await store.save(patch)
  if (!ok) return
  window.$toast?.(`已切换为「${THEME_PRESETS.find(t => t.key === key)?.name || key}」主题`, 'success')
}
async function setBrowser(key) {
  // 统一构造不可变新对象：不就地改 s.value.defaultBrowser，
  // 否则 store.save 的浅拷贝 prev 与当前值共享嵌套对象，失败回滚会失效。
  const base = { ...s.value.defaultBrowser }
  // system 和 custom 直接允许
  if (key === 'system') {
    if (!(await store.save({ defaultBrowser: { ...base, preset: 'system', path: '' } }))) return
    window.$toast('✅ 已切换为系统默认浏览器', 'success')
    return
  }
  if (key === 'custom') {
    if (!(await store.save({ defaultBrowser: { ...base, preset: 'custom' } }))) return
    window.$toast('请填写自定义浏览器路径', 'info')
    return
  }
  // 检测浏览器是否安装
  window.$toast('正在检测浏览器…', 'info')
  try {
    const browsers = await window.api.invoke('browser:detect')
    if (!browsers || !browsers[key] || !browsers[key].installed) {
      window.$toast(`❌ 本机未检测到 ${key} 浏览器`, 'warn')
      return  // 不切换，保持原浏览器
    }
    if (!(await store.save({ defaultBrowser: { ...base, preset: key, path: '' } }))) return
    window.$toast(`✅ 已切换为 ${key}`, 'success')
  } catch (e) {
    window.$toast('⚠️ 检测失败，已阻止切换', 'warn')
  }
}

async function pickBrowser() {
  const r = await window.api.invoke('browser:pick')
  if (!r || r.canceled || !r.path) return
  if (!(await store.save({ defaultBrowser: { ...s.value.defaultBrowser, path: r.path } }))) return
  window.$toast('已选择自定义浏览器（路径已授权）', 'success')
}

async function enforceLimitNow() {
  await window.api.invoke('preview:enforceLimit')
  await refreshCache()
  window.$toast('已按缓存上限清理预览图', 'success')
}

async function autoDetectProxy() {
  proxyMsg.value = '检测中…'
  const r = await window.api.invoke('proxy:detect')
  if (r && r.found) {
    proxyForm.enabled = true
    proxyForm.host = r.host
    proxyForm.port = r.port
    if (r.type) proxyForm.type = r.type
    proxyMsg.value = `✅ 已填入 ${r.host}:${r.port}（${r.source}），请点击「保存代理」生效`
  } else {
    proxyMsg.value = '未检测到系统代理'
  }
}

function onCustomColorChange() {
  if (!s.value.customAccentColor) return
  store.applyTheme()
  save()
}

function resetCustomColor() {
  // 只传 patch，不就地改 s.value：否则保存失败时 prev 已是新值，回滚成空操作
  store.save({ customAccentColor: '#6366f1' })
}

/**
 * 切库 / 重置数据目录后统一收尾：
 * 清理启动缓存 → 从新库重新加载设置、分类、书签、保险箱与任务列表。
 * 顺序很重要：先 settings.load() 拿到新库配置，绝不能用旧库设置反写新库。
 */
async function refreshAppState() {
  clearBootCaches()
  // 数据根目录切换：旧库的巡检队列 / 冷却 / 在途代次全部作废
  resetEnrichmentRuntime()
  // 撤销栈指向旧数据目录里的书签 ID，切库后必须清空，否则 Ctrl+Z 会打空
  useBookmarksStore().clearUndoStack()
  await store.load()
  // 数据根目录切换后环境注册表整体变化，侧边栏环境列表必须立即刷新
  await useWorkspaceStore().load()
  await Promise.all([
    useCategoriesStore().load(),
    useBookmarksStore().reload(),
    useVaultStore().load(),
    useJobsStore().load()
  ])
  dataDirInfo.value = await window.api.invoke('dataDir:get')
}

async function changeDataDir() {
  const pick = await window.api.invoke('dataDir:pick')
  if (!pick || pick.canceled) return
  const r = await window.api.invoke('dataDir:set', pick.path)
  if (!r || !r.ok) {
    window.$toast('更改失败: ' + (r?.error || '未知错误'), 'error')
    return
  }
  await refreshAppState()
  window.$toast('数据目录已更改', 'success')
}

function resetDataDir() {
  confirmAction('恢复默认数据目录？现有数据不会自动迁移。', async () => {
    const r = await window.api.invoke('dataDir:reset')
    if (!r || !r.ok) {
      window.$toast('恢复失败: ' + (r?.error || '未知错误'), 'error')
      return
    }
    await refreshAppState()
    window.$toast('已恢复默认数据目录', 'success')
  }, { title: '恢复默认数据目录', confirmText: '恢复' })
}

// ---- 数据根目录 ----
// Electron 不支持原生 prompt，统一走应用内浮层输入框（P1-08）
function addWorkspace() {
  overlay.open('prompt', {
    title: '新增数据根目录',
    label: '目录名称',
    placeholder: '输入数据根目录名称',
    onSubmit: (rawName) => createWorkspace(rawName)
  })
}

async function createWorkspace(name) {
  const trimmed = String(name || '').trim()
  if (!trimmed) return
  const pick = await window.api.invoke('dataDir:pick')
  if (pick.canceled) return
  const current = Array.isArray(s.value.workspaces) ? s.value.workspaces : []
  // 检查是否已存在同路径
  if (current.some(w => w.dir === pick.path)) {
    window.$toast('该目录已存在于数据根目录列表中', 'warn')
    return
  }
  // 不就地 push：构造新数组交给 save，失败时 store 能整体回滚
  const next = [...current, { name: trimmed, dir: pick.path }]
  if (!(await store.save({ workspaces: next }))) return
  window.$toast(`数据根目录「${trimmed}」已添加`, 'success')
}

function switchWorkspace(dir) {
  confirmAction('切换到该数据根目录？\n切换后会立即从新库重新加载，无需重启。\n\n继续？', async () => {
    const r = await window.api.invoke('dataDir:set', dir)
    if (!r || !r.ok) {
      window.$toast('切换失败: ' + (r?.error || '未知错误'), 'error')
      return
    }
    // 先切换并从新库重新加载，再把数据根目录指针写入新库，避免旧设置污染
    await refreshAppState()
    if (!(await store.save({ currentWorkspace: dir }))) return
    window.$toast('数据根目录已切换', 'success')
  }, { title: '切换数据根目录', confirmText: '切换' })
}

function deleteWorkspace(idx) {
  if (!s.value.workspaces || !s.value.workspaces[idx]) return
  const ws = s.value.workspaces[idx]
  if (s.value.currentWorkspace === ws.dir) {
    window.$toast('不能删除当前数据根目录', 'warn')
    return
  }
  confirmAction(`确定删除数据根目录「${ws.name}」？\n（不会删除目录中的数据文件）`, async () => {
    // 不就地 splice：filter 出新数组交给 save，失败可整体回滚
    const next = s.value.workspaces.filter((_, index) => index !== idx)
    if (!(await store.save({ workspaces: next }))) return
    window.$toast('数据根目录已删除', 'info')
  }, { title: '删除数据根目录', confirmText: '删除' })
}

// ---- 应用锁定 ----
async function setLockPassword() {
  const pw = lockPasswordInput.value
  const confirmPw = lockPasswordConfirm.value
  lockMsg.value = ''
  if (!pw) {
    lockMsg.value = '请输入密码'
    lockMsgType.value = 'error'
    return
  }
  if (pw.length < 4) {
    lockMsg.value = '密码至少 4 个字符'
    lockMsgType.value = 'error'
    return
  }
  if (pw !== confirmPw) {
    lockMsg.value = '两次输入的密码不一致'
    lockMsgType.value = 'error'
    return
  }
  lockSaving.value = true
  try {
    // 使用 Web Crypto API 派生并存储（前端计算，通过 IPC 保存）
    const encoder = new TextEncoder()
    const salt = crypto.getRandomValues(new Uint8Array(16))
    const saltHex = Array.from(salt).map(b => b.toString(16).padStart(2, '0')).join('')
    const keyMaterial = await crypto.subtle.importKey('raw', encoder.encode(pw), 'PBKDF2', false, ['deriveBits'])
    const derivedBits = await crypto.subtle.deriveBits(
      { name: 'PBKDF2', salt, iterations: 100000, hash: 'SHA-256' },
      keyMaterial, 256
    )
    const hashHex = Array.from(new Uint8Array(derivedBits)).map(b => b.toString(16).padStart(2, '0')).join('')
    const sealed = saltHex + ':' + hashHex
    // 不再就地改 s.value：交给 store.save 的 patch 合并，
    // 这样保存失败时 store 能完整回滚到落盘前的状态。
    if (!(await store.save({ lockPassword: sealed, lockEnabled: true }))) return
    // 刚设置密码后当前会话视为已解锁，否则下一次空闲计时会立刻把自己锁死
    store.lockUnlocked = true
    lockPasswordInput.value = ''
    lockPasswordConfirm.value = ''
    lockMsg.value = '密码已设置，下次启动时生效'
    lockMsgType.value = 'success'
    window.$toast('密码已设置', 'success')
  } catch (e) {
    lockMsg.value = '设置失败: ' + (e.message || e)
    lockMsgType.value = 'error'
  } finally {
    // 必须放进 finally：任何异常 / 提前 return 都不能把按钮永久锁死
    lockSaving.value = false
  }
}

function clearLockPassword() {
  confirmAction('确定禁用应用锁定？', async () => {
    lockPasswordInput.value = ''
    lockPasswordConfirm.value = ''
    lockMsg.value = ''
    // 同上：只传 patch，不就地改 s.value，保证失败可回滚
    if (!(await store.save({ lockPassword: '', lockEnabled: false }))) return
    window.$toast('应用锁定已禁用', 'info')
  }, { title: '禁用应用锁定', confirmText: '禁用' })
}

// ---- 版本更新 ----
async function checkUpdate() {
  checkingUpdate.value = true
  try {
    const r = await window.api.invoke('updater:check', false)
    if (r && typeof r === 'object' && r.state) updaterState.value = r
    else updaterState.value = { state: 'error', message: '检查更新返回异常' }
  } catch (e) {
    updaterState.value = { state: 'error', message: e?.message || String(e) }
  } finally {
    checkingUpdate.value = false
  }
}

async function openReleases() {
  const r = await window.api.invoke('updater:openReleases')
  if (r?.error) window.$toast(r.error, 'error')
}
</script>
