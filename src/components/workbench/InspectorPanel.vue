<template>
  <aside class="wb-inspector wb-drawer-panel">
    <Transition name="fade" mode="out-in">
      <div v-if="bookmark" key="content" class="wb-inspector__panel">
      <header class="wb-inspector__head">
        <BookmarkFavicon :bookmark="bookmark" :size="22" />
        <div class="min-w-0 flex-1">
          <div class="wb-inspector__domain">{{ domain }}</div>
          <div class="wb-inspector__sub">{{ categoryPath }}</div>
        </div>
        <button
          class="wb-icon-btn"
          :disabled="refreshingServer"
          :title="refreshingServer ? '正在全面刷新…' : '全面刷新：状态 / 画像 / Geo / WHOIS / 预览 / 图标'"
          @click="refreshSiteInfo"
        >
          <FluentIcon name="refresh" :size="15" />
        </button>
        <button
          class="wb-icon-btn wb-inspector__star"
          :data-on="bookmark.pinned"
          :title="bookmark.pinned ? '取消星标' : '星标置顶'"
          @click="toggleStar"
        >
          <FluentIcon name="star" :size="15" />
        </button>
        <button class="wb-icon-btn" title="生成二维码" @click="showQr">
          <FluentIcon name="qr" :size="15" />
        </button>
        <button class="wb-icon-btn" title="收起详情 (Space)" @click="wb.inspectorOpen = false">
          <FluentIcon name="close" :size="14" />
        </button>
      </header>

      <div class="wb-inspector__scroll">
        <!-- 选中即秒检的轻量状态条 -->
        <Transition name="fade">
          <div v-if="autoInspecting" class="wb-inspecting-bar">
            <span class="wb-inspecting-bar__dot"></span>
            正在自动检测站点信息…
          </div>
        </Transition>

        <!-- 官方地址变更提示条 -->
        <Transition name="fade">
          <div v-if="showRedirectBanner" class="wb-redirect">
          <div class="wb-redirect__head">
            <FluentIcon name="warning" :size="15" />
            <strong>{{ redirectTitle }}</strong>
          </div>
          <div class="wb-redirect__msg">{{ bookmark.statusMessage || '官方地址已跳转' }}</div>
          <code class="wb-redirect__url" :title="bookmark.finalUrl">{{ bookmark.finalUrl }}</code>
          <div class="wb-redirect__actions">
            <button class="btn-accent text-xs" @click="applyFinalUrl">一键更新为新地址</button>
            <button class="btn-ghost text-xs" @click="ignoreRedirect">忽略</button>
          </div>
        </div>
        </Transition>

        <!-- 安全与行为检测证据面板：始终展示全部状态（含安全 / 未检测） -->
        <section class="wb-security" :data-level="security.effectiveLevel">
          <div class="wb-security__head">
            <span class="wb-security__icon" :data-level="security.effectiveLevel">
              <FluentIcon name="shield" :size="15" />
            </span>
            <strong class="wb-security__title">安全与行为检测</strong>
            <span class="wb-security__badge" :data-level="security.effectiveLevel">{{ securityStateLabel }}</span>
            <span v-if="security.score" class="wb-security__score">{{ security.score }}</span>
            <span class="wb-security__time">{{ securityCheckedLabel }}</span>
          </div>
          <p class="wb-security__summary">{{ security.summary || '尚未进行安全与行为检测。' }}</p>
          <div v-if="securityCategoryChips.length" class="wb-security__categories">
            <span v-for="chip in securityCategoryChips" :key="chip.key" class="wb-security__category">{{ chip.label }}</span>
          </div>
          <div v-if="security.feedsMatched.length || security.cloudMatched.length" class="wb-security__sources">
            <span v-for="name in security.feedsMatched" :key="'feed-' + name" class="wb-security__source">{{ name }}</span>
            <span v-for="name in security.cloudMatched" :key="'cloud-' + name" class="wb-security__source wb-security__source--cloud">{{ name }}</span>
          </div>
          <template v-if="security.signals.length">
            <button
              v-if="security.effectiveLevel !== 'danger'"
              type="button"
              class="wb-security__toggle"
              :aria-expanded="signalsOpen"
              @click="signalsOpen = !signalsOpen"
            >
              <FluentIcon name="chevronRight" :size="11" :class="['wb-security__chevron', { 'is-open': signalsOpen }]" />
              {{ signalsOpen ? '收起检出证据' : `展开检出证据（${security.signals.length}）` }}
            </button>
            <Transition name="wb-collapse">
              <div v-if="signalsOpen || security.effectiveLevel === 'danger'" class="wb-collapse">
                <ul class="wb-security__signals">
                  <li v-for="(signal, index) in security.signals" :key="signal.code || index" class="wb-security__signal">
                    <span class="wb-security__severity" :data-severity="signal.severity">{{ severityLabel(signal.severity) }}</span>
                    <div class="min-w-0">
                      <div class="wb-security__signal-title">{{ signal.title }}</div>
                      <p v-if="signal.detail && signal.detail !== signal.title" class="wb-security__signal-detail">{{ signal.detail }}</p>
                    </div>
                  </li>
                </ul>
              </div>
            </Transition>
          </template>
          <div class="wb-security__actions">
            <button class="btn-ghost text-xs" :disabled="securityScanning" @click="scanSecurityNow">
              {{ securityScanning ? '扫描中…' : '立即安全扫描' }}
            </button>
            <button v-if="security.trusted" class="btn-ghost text-xs" @click="toggleSecurityTrust">
              {{ securityTrustLabel }}
            </button>
            <button v-else class="btn-ghost text-xs" @click="toggleSecurityTrust">信任此站点</button>
          </div>
        </section>

        <!-- 封面大图：优先 OpenGraph 预览图，其次网页截图；无图时展示站点名片 -->
        <div class="wb-cover" :style="coverStyle" :data-fit="coverFit">
          <img
            v-if="coverUrl && !imageFailed"
            :src="coverUrl"
            alt=""
            class="wb-cover__img"
            :data-fit="coverFit"
            :data-loaded="coverLoaded"
            @load="onCoverLoad"
            @error="imageFailed = true"
          />
          <div v-else class="wb-cover__nameplate" :style="nameplateStyle" :data-loading="autoInspecting">
            <div class="wb-cover__site-head">
              <BookmarkFavicon :bookmark="bookmark" :size="44" />
              <div class="min-w-0">
                <div class="wb-cover__site-name">{{ site.siteName }}</div>
                <div class="wb-cover__site-meta">
                  <span v-if="site.siteType" class="wb-cover__site-type">{{ site.siteType }}</span>
                  <span v-if="site.badge" class="wb-cover__site-tech">{{ site.badge }}</span>
                </div>
              </div>
            </div>
            <p v-if="site.summary" class="wb-cover__site-summary">{{ site.summary }}</p>
            <span v-if="autoInspecting" class="wb-cover__site-scan">正在自动获取站点信息…</span>
          </div>
          <span
            class="wb-cover__badge"
            :data-status="bookmark.status || 'unknown'"
            :title="httpTitle"
          >
            <i class="wb-card__status-dot"></i>
            {{ statusLabel }}
          </span>
        </div>

        <div class="wb-inspector__body">
          <!-- 标题：输入即更新（300ms 防抖），回车 / 失焦立即落库 -->
          <label class="wb-field">
            <span class="wb-field__label">标题</span>
            <input
              ref="titleInput"
              v-model="draftTitle"
              class="input wb-field__input"
              @input="scheduleTitleSave"
              @keydown.enter.prevent="flushTitle"
              @blur="flushTitle"
            />
          </label>
          <Transition name="fade">
            <div v-if="bookmark.titleChanged && bookmark.remoteTitle" class="wb-title-change">
              <span class="truncate" :title="bookmark.remoteTitle">远端标题：{{ bookmark.remoteTitle }}</span>
              <button class="wb-inspector__link" @click="syncRemoteTitle">同步新标题</button>
            </div>
          </Transition>
          <!-- URL：校验通过后即时更新，非法值不落库 -->
          <label class="wb-field">
            <span class="wb-field__label">
              URL
              <Transition name="fade">
                <span v-if="urlInvalid" class="wb-field__error">格式不正确</span>
              </Transition>
            </span>
            <input
              v-model="draftUrl"
              class="input wb-field__input wb-mono"
              :data-invalid="urlInvalid"
              spellcheck="false"
              @input="scheduleUrlSave"
              @keydown.enter.prevent="flushUrl"
              @blur="flushUrl"
            />
          </label>

          <!-- 简介：输入即更新（400ms 防抖） -->
          <label class="wb-field">
            <span class="wb-field__label">简介</span>
            <textarea
              v-model="draftDescription"
              class="input wb-notes wb-description"
              rows="2"
              placeholder="一句话描述这个书签"
              @input="scheduleDescriptionSave"
            ></textarea>
          </label>

          <!-- 专业动作：离线阅读 / 稍后阅读 / 链接净化 -->
          <div class="wb-inspector__actions">
            <button class="wb-action-chip" title="从正文仓库打开离线阅读器 (R)" @click="openReader">
              <FluentIcon name="reader" :size="14" />
              <span>离线阅读</span>
            </button>
            <button
              class="wb-action-chip"
              :data-on="bookmark.readStatus === 'reading'"
              title="加入 / 移出稍后阅读"
              @click="toggleReading"
            >
              <FluentIcon name="bookmark" :size="14" />
              <span>{{ bookmark.readStatus === 'reading' ? '已稍后读' : '稍后阅读' }}</span>
            </button>
            <button class="wb-action-chip" :disabled="cleaning" title="跟踪重定向并剥离追踪参数" @click="cleanUrl">
              <FluentIcon name="sparkle" :size="14" />
              <span>{{ cleaning ? '净化中…' : '净化链接' }}</span>
            </button>
          </div>

          <!-- 富媒体元数据 -->
          <div v-if="bookmark.repoMeta || bookmark.videoDuration" class="wb-rich-meta">
            <span v-if="bookmark.repoMeta?.stars" class="wb-rich-meta__item">★ {{ repoStars }}</span>
            <span v-if="bookmark.repoMeta?.language" class="wb-rich-meta__item">{{ bookmark.repoMeta.language }}</span>
            <span v-if="bookmark.repoMeta?.release" class="wb-rich-meta__item">{{ bookmark.repoMeta.release }}</span>
            <span v-if="bookmark.videoDuration" class="wb-rich-meta__item">时长 {{ bookmark.videoDuration }}</span>
          </div>

          <!-- 分类下拉树 -->
          <div class="wb-field">
            <span class="wb-field__label">分类</span>
            <CategorySelect :model-value="bookmark.categoryId || ''" @update:model-value="saveCategory" />
          </div>

          <!-- 多标签输入 -->
          <div class="wb-field">
            <span class="wb-field__label">标签</span>
            <TagInput :tags="bookmark.tags || []" @update:tags="saveTags" />
          </div>

          <!-- Markdown 备忘录 -->
          <div class="wb-field">
            <div class="wb-field__label flex items-center">
              <span>备忘录</span>
              <span class="wb-inspector__hint">Markdown</span>
              <span class="wb-segment wb-segment--mini ml-auto">
                <button
                  class="wb-segment__btn"
                  :data-active="!notePreview"
                  @click.prevent="notePreview = false"
                >编辑</button>
                <button
                  class="wb-segment__btn"
                  :data-active="notePreview"
                  @click.prevent="notePreview = true"
                >预览</button>
              </span>
            </div>
            <Transition name="fade" mode="out-in">
              <textarea
                v-if="!notePreview"
                key="edit"
                v-model="draftNotes"
                class="input wb-notes"
                rows="6"
                placeholder="支持 Markdown：**粗体**、`代码`、[链接](https://…)"
                @input="scheduleSaveNotes"
              ></textarea>
              <div v-else key="preview" ref="notesEl" class="wb-notes wb-markdown" v-html="renderedNotes" @click="onNotesClick"></div>
            </Transition>
          </div>

          <!-- 站点概览与功能画像：类型 / 能力 / 技术栈 / 关键词 -->
          <div class="wb-field wb-site-overview">
            <div class="wb-field__label flex items-center">
              <span>站点概览与功能画像</span>
              <span v-if="refreshingServer" class="wb-inspector__hint ml-auto">刷新中…</span>
            </div>

            <!-- 站点名与摘要：即便已有封面也始终展示，摘要默认两行折叠 -->
            <div class="wb-site-intro">
              <div class="wb-site-intro__head">
                <span class="wb-site-intro__name" :title="site.siteName">{{ site.siteName }}</span>
                <span v-if="site.siteType" class="wb-site-intro__type">{{ site.siteType }}</span>
              </div>
              <p
                v-if="site.summary"
                class="wb-site-intro__summary"
                :data-expanded="summaryExpanded"
                :title="summaryExpanded ? '点击收起' : '点击展开完整摘要'"
                @click="summaryExpanded = !summaryExpanded"
              >{{ site.summary }}</p>
            </div>

            <template v-if="hasSiteInfo">
              <div v-if="site.siteType || site.lang || site.author" class="wb-kv wb-site-overview__kv">
                <span>站点类型</span><b>{{ site.siteType || '网站' }}</b>
                <template v-if="site.lang"><span>页面语言</span><b>{{ site.lang }}</b></template>
                <template v-if="site.author"><span>作者</span><b>{{ site.author }}</b></template>
              </div>

              <div v-if="site.capabilities.length || site.rssUrl" class="wb-site-chip-row">
                <span v-for="capability in site.capabilities" :key="capability" class="wb-site-chip">
                  {{ capability }}
                </span>
                <button v-if="site.rssUrl" class="wb-site-chip wb-site-chip--action" @click="copyRss">
                  复制 RSS
                </button>
              </div>

              <div v-if="techChips.length" class="wb-site-chip-row">
                <span class="wb-site-chip-row__label">技术栈</span>
                <span v-for="tech in techChips" :key="tech" class="wb-site-chip wb-site-chip--tech">{{ tech }}</span>
              </div>

              <div v-if="site.keywords.length" class="wb-site-chip-row">
                <span class="wb-site-chip-row__label">关键词</span>
                <button
                  v-for="keyword in site.keywords"
                  :key="keyword"
                  class="wb-site-keyword"
                  :data-on="isKeywordTagged(keyword)"
                  :title="isKeywordTagged(keyword) ? '已添加为标签' : '点击添加为标签'"
                  @click="addKeywordTag(keyword)"
                ># {{ keyword }}</button>
              </div>
            </template>
            <div v-else class="wb-inspector__muted">
              {{ autoInspecting || refreshingServer ? '正在自动检测站点信息…' : '尚未获取站点画像' }}
            </div>
          </div>

          <!-- 网络体检：HTTP 状态 / 响应耗时 / 最近检测 + 多次联网复检 -->
          <div class="wb-field">
            <div class="wb-field__label flex items-center">
              <span>网络体检</span>
              <div class="wb-field__label-actions">
                <button
                  class="wb-inspector__link"
                  :disabled="checking"
                  title="随时可反复点击，不受冷却拦截（只重新检测网络状态）"
                  @click="recheck"
                >
                  {{ checking ? '检测中…' : '再次检测' }}
                </button>
                <button
                  class="wb-inspector__link"
                  :disabled="diagnosing"
                  title="多轮联网核验：迁移 / 停放 / 域名过期 / Wayback 历史"
                  @click="diagnoseLink"
                >
                  {{ diagnosing ? '诊断中…' : '联网深度诊断' }}
                </button>
              </div>
            </div>

            <div class="wb-metrics">
              <div class="wb-metric">
                <span class="wb-metric__label">HTTP 状态</span>
                <b
                  class="wb-metric__value"
                  :data-status="bookmark.status || 'unknown'"
                  :title="httpTitle"
                >{{ httpLabel }}</b>
              </div>
              <div class="wb-metric">
                <span class="wb-metric__label">响应耗时</span>
                <b class="wb-metric__value" :title="latencyTitle">{{ latencyLabel }}</b>
              </div>
              <div class="wb-metric">
                <span class="wb-metric__label">最近检测</span>
                <b class="wb-metric__value wb-metric__value--time" :title="checkedTitle">{{ checkedLabel }}</b>
              </div>
            </div>

            <!-- 多次检测计数 + 历史轨迹折叠 -->
            <div v-if="checkCountLabel || diagnosisHistory.length" class="wb-check-count" :title="checkCountLabel">
              <FluentIcon name="refresh" :size="12" />
              <span v-if="checkCountLabel">{{ checkCountLabel }}</span>
              <button
                v-if="diagnosisHistory.length"
                class="wb-inspector__link ml-auto"
                @click="historyOpen = !historyOpen"
              >
                {{ historyOpen ? '收起历史' : `历史记录（${diagnosisHistory.length}）` }}
              </button>
            </div>
            <!-- 折叠动画要求单子元素：外层承担 0fr/1fr 过渡，内层才是历史列表本体 -->
            <Transition name="wb-collapse">
              <div v-if="historyOpen && diagnosisHistory.length" class="wb-collapse">
                <div class="wb-diag-history">
                  <div v-for="(row, index) in diagnosisHistory" :key="index" class="wb-diag-history__row">
                    <span class="wb-diag-history__time">{{ historyTime(row.at) }}</span>
                    <span class="wb-diag-history__status" :data-status="row.status || 'unknown'">
                      {{ statusLabelOf(row) }}
                    </span>
                    <span class="wb-diag-history__via">{{ viaLabel(row.via) }}</span>
                    <span class="wb-diag-history__ms">{{ row.ms ? `${row.ms}ms` : '—' }}</span>
                    <span class="wb-diag-history__reason truncate" :title="row.reason || ''">{{ reasonLabel(row.reason) }}</span>
                  </div>
                </div>
              </div>
            </Transition>

            <!-- 诊断结论横幅：迁移 / 页面移除 / 需代理 / 本地探活 / 关闭 -->
            <div v-if="diagnosisBanner" class="wb-diag-banner" :data-tone="diagnosisBanner.tone">
              <div class="wb-diag-banner__head">
                <FluentIcon :name="diagnosisBanner.icon" :size="13" />
                <span class="wb-diag-banner__title">{{ diagnosisBanner.title }}</span>
              </div>
              <p v-if="diagnosisBanner.detail" class="wb-diag-banner__detail">{{ diagnosisBanner.detail }}</p>
              <p v-if="diagnosisBanner.summary" class="wb-diag-banner__detail">{{ diagnosisBanner.summary }}</p>
              <div v-if="diagnosisBanner.actions.length" class="wb-diag-banner__actions">
                <button
                  v-for="action in diagnosisBanner.actions"
                  :key="action.id"
                  class="btn text-xs"
                  :class="{ 'btn-accent': action.primary }"
                  @click="runDiagnosisAction(action.id)"
                >
                  {{ action.label }}
                </button>
              </div>
            </div>

            <!-- 失败 / 异常原因直接外显，不再只藏在 title 里 -->
            <div v-if="diagnostic" class="wb-diag" :data-status="bookmark.status || 'unknown'">
              <FluentIcon name="warning" :size="13" />
              <span class="wb-diag__text" :title="diagnostic">{{ diagnostic }}</span>
            </div>

            <div v-if="isDead" class="wb-wayback">
              <button class="wb-inspector__link" :disabled="waybackLoading" @click="lookupWayback">
                {{ waybackLoading ? '正在查询互联网档案馆…' : '从互联网档案馆回溯' }}
              </button>
              <div v-if="wayback?.available" class="wb-wayback__card">
                <div class="wb-wayback__url" :title="wayback.snapshotUrl">{{ wayback.snapshotUrl }}</div>
                <div class="wb-wayback__actions">
                  <button class="btn text-xs" @click="openWayback">打开快照</button>
                  <button class="btn text-xs" :disabled="offlineSaving" @click="archiveWayback">
                    {{ offlineSaving ? '保存中…' : '离线保存' }}
                  </button>
                  <button class="btn-accent text-xs" @click="replaceWithWayback">替换链接</button>
                </div>
              </div>
              <div v-else-if="wayback && !wayback.available" class="wb-inspector__muted">
                未找到可用快照
              </div>
            </div>
          </div>

          <!-- 服务器与域名信息：IP / Server / GeoIP / WHOIS / 官方跳转 -->
          <div class="wb-field wb-server-section">
            <div class="wb-field__label flex items-center">
              <span>服务器与域名</span>
              <span v-if="autoInspecting || refreshingServer" class="wb-inspector__hint ml-auto">检测中…</span>
            </div>

            <div v-if="serverRows.length" class="wb-kv">
              <template v-for="row in serverRows" :key="row.label">
                <span>{{ row.label }}</span>
                <b :class="{ 'wb-kv__copy': row.copyable }" :title="row.title || row.value">
                  <span class="truncate">{{ row.value }}</span>
                  <button
                    v-if="row.copyable"
                    class="wb-copy-mini"
                    type="button"
                    :title="`复制${row.label}`"
                    @click="copyText(row.value, row.label)"
                  >复制</button>
                </b>
              </template>
            </div>
            <div v-else class="wb-inspector__muted">
              {{ autoInspecting || refreshingServer ? '正在自动检测服务器位置…' : '尚未解析服务器信息，可点击右上角刷新按钮' }}
            </div>

            <div v-if="hasWhois" class="wb-whois">
              <div v-if="bookmark.whois?.registrar" class="wb-whois__row">
                <span>注册商</span><b class="truncate" :title="bookmark.whois.registrar">{{ bookmark.whois.registrar }}</b>
              </div>
              <div v-if="whoisExpiryText" class="wb-whois__row">
                <span>到期日</span>
                <b :class="{ 'wb-whois__expiry--warn': isExpiringSoon }">
                  {{ whoisExpiryText }}
                  <em v-if="whoisDaysRemaining != null">（{{ whoisDaysRemaining }} 天）</em>
                </b>
              </div>
              <div v-if="whoisStatusText" class="wb-whois__row">
                <span>域名状态</span><b class="truncate" :title="whoisStatusText">{{ whoisStatusText }}</b>
              </div>

              <button
                v-if="hasWhoisExtra"
                class="wb-inspector__link wb-whois__toggle"
                @click="whoisExpanded = !whoisExpanded"
              >
                {{ whoisExpanded ? '收起 WHOIS 扩展信息' : '展开 WHOIS 扩展信息（注册 / 更新 / DNS）' }}
              </button>
              <div v-if="whoisExpanded && hasWhoisExtra" class="wb-whois__extra">
                <div v-if="bookmark.whois?.creationDate" class="wb-whois__row">
                  <span>注册日期</span><b>{{ toDateOnly(bookmark.whois.creationDate) }}</b>
                </div>
                <div v-if="bookmark.whois?.updatedDate" class="wb-whois__row">
                  <span>更新日期</span><b>{{ toDateOnly(bookmark.whois.updatedDate) }}</b>
                </div>
                <div v-if="bookmark.whois?.registrant" class="wb-whois__row">
                  <span>注册人</span><b class="truncate" :title="bookmark.whois.registrant">{{ bookmark.whois.registrant }}</b>
                </div>
                <div v-if="whoisNameServers" class="wb-whois__row">
                  <span>DNS 服务器</span><b class="truncate" :title="whoisNameServers">{{ whoisNameServers }}</b>
                </div>
                <div v-if="bookmark.whois?.dnssec" class="wb-whois__row">
                  <span>DNSSEC</span><b>{{ bookmark.whois.dnssec }}</b>
                </div>
              </div>
            </div>
          </div>

          <!-- 凭证绑定：DPAPI 加密，按域匹配 -->
          <div class="wb-field">
            <div class="wb-field__label flex items-center">
              <span>凭证绑定</span>
              <button class="wb-inspector__link ml-auto" @click="openCredentials">
                {{ credentials.length ? '管理' : '添加' }}
              </button>
            </div>
            <div v-if="credentials.length" class="wb-cred-list">
              <div v-for="cred in credentials" :key="cred.id" class="wb-cred-card">
                <span class="wb-cred-card__user">{{ cred.username || '(无用户名)' }}</span>
                <code class="wb-cred-card__pass">{{ revealed[cred.id] || '••••••••' }}</code>
                <button class="wb-inspector__link" @click="revealCredential(cred)">
                  {{ revealed[cred.id] ? '隐藏' : '查看' }}
                </button>
              </div>
            </div>
            <div v-else class="wb-inspector__muted">该域名尚未绑定账号密码</div>
          </div>

          <!-- 相关推荐：共同标签 + 同域名 -->
          <div v-if="related.length" class="wb-field">
            <span class="wb-field__label">相关书签</span>
            <div class="wb-related">
              <button v-for="item in related" :key="item.id" class="wb-related__item" @click="wb.selectOne(item.id)">
                <BookmarkFavicon :bookmark="item" :size="18" />
                <span class="wb-related__title">{{ item.title || item.url }}</span>
                <span class="wb-related__domain">{{ domainOf(item.url) }}</span>
              </button>
            </div>
          </div>

          <!-- 底部元数据：添加 / 打开 / 最近访问 / GitHub 统计 -->
          <div
            v-if="addedAtText || openCount > 0 || lastOpenedText || bookmark.repoMeta?.stars || bookmark.repoMeta?.forks != null"
            class="wb-inspector__stats"
          >
            <span v-if="addedAtText" class="wb-inspector__stat" :title="`添加时间：${addedAtFull}`">
              添加 {{ addedAtText }}
            </span>
            <span v-if="openCount > 0" class="wb-inspector__stat" :title="`累计打开 ${openCount} 次`">
              打开 {{ openCount }} 次
            </span>
            <span v-if="lastOpenedText" class="wb-inspector__stat" :title="`最近访问：${lastOpenedFull}`">
              访问 {{ lastOpenedText }}
            </span>
            <span v-if="bookmark.repoMeta?.stars" class="wb-inspector__stat" :title="`GitHub Stars：${bookmark.repoMeta.stars}`">
              ★ {{ repoStars }}
            </span>
            <span v-if="bookmark.repoMeta?.forks != null" class="wb-inspector__stat" :title="`GitHub Forks：${bookmark.repoMeta.forks}`">
              ⑂ {{ forkLabel }}
            </span>
          </div>
        </div>
      </div>

      <footer class="wb-inspector__foot">
        <template v-if="bookmark.recycled">
          <button class="btn" title="复制链接" @click="actions.copyUrl(bookmark)">
            <FluentIcon name="copy" :size="14" />
          </button>
          <button class="btn flex-1" @click="restoreRecycled">
            <FluentIcon name="refresh" :size="14" /> 还原
          </button>
          <button class="btn btn-danger flex-1" @click="deleteRecycled">
            <FluentIcon name="trash" :size="14" /> 彻底删除
          </button>
        </template>
        <template v-else>
          <button class="btn-primary flex-1" @click="actions.openExternal(bookmark)">打开</button>
          <button class="btn" title="复制链接" @click="actions.copyUrl(bookmark)">
            <FluentIcon name="copy" :size="14" />
          </button>
          <button class="btn" :title="bookmark.archived ? '取消归档' : '归档'" @click="toggleArchive">
            <FluentIcon name="archive" :size="14" />
          </button>
          <button class="btn btn-danger" title="移入回收站" @click="actions.remove(bookmark)">
            <FluentIcon name="trash" :size="14" />
          </button>
        </template>
      </footer>
      </div>

      <div v-else key="empty" class="wb-inspector__empty">
        <span class="wb-empty__icon"><FluentIcon name="info" :size="24" /></span>
        <p class="wb-empty__title">未选择书签</p>
        <p class="wb-empty__hint">在列表中选择一条书签，或按 Space 打开详情</p>
      </div>
    </Transition>
  </aside>
</template>

<script setup>
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import FluentIcon from '../shell/FluentIcon.vue'
import BookmarkFavicon from './BookmarkFavicon.vue'
import CategorySelect from './CategorySelect.vue'
import TagInput from './TagInput.vue'
import { useWorkbenchStore } from '../../stores/workbench.js'
import { useBookmarksStore } from '../../stores/bookmarks.js'
import { useCategoriesStore } from '../../stores/categories.js'
import { useUiStore } from '../../stores/ui.js'
import { useSettingsStore } from '../../stores/settings.js'
import { useBookmarkActions } from '../../composables/useBookmarkActions.js'
import { useEnrichment } from '../../composables/useEnrichment.js'
import { useOverlay } from '../../composables/useOverlay.js'
import { useConfirm } from '../../composables/useConfirm.js'
import { renderMarkdown } from '../../utils/markdown.js'
import { siteCardModel, publicIpOf, normalizeCountry, securityModel, securityTrustScope, applySiteInspection, statusDisplayOf } from '../../utils/siteCard.js'
import { diagnosisBannerOf, recheckPatchOf } from '../../utils/linkDiagnosis.js'

const wb = useWorkbenchStore()
const bm = useBookmarksStore()
const cats = useCategoriesStore()
const ui = useUiStore()
const settings = useSettingsStore()
const actions = useBookmarkActions()
const enrichment = useEnrichment()
const overlay = useOverlay()
const confirmAction = useConfirm()
const router = useRouter()

const bookmark = computed(() => wb.activeBookmark)
const trustedDomains = computed(() => settings.settings.security?.trustedDomains || [])
const site = computed(() => siteCardModel(bookmark.value || {}, trustedDomains.value))
const security = computed(() =>
  securityModel(bookmark.value || {}, trustedDomains.value)
)
const securityCheckedLabel = computed(() =>
  security.value.checkedAt
    ? new Date(security.value.checkedAt).toLocaleString('zh-CN', { hour12: false })
    : '尚未检测'
)
/** 安全态用更明确的「未发现风险」文案，其余沿用模型标签 */
const securityStateLabel = computed(() =>
  security.value.effectiveLevel === 'safe' ? '未发现风险' : security.value.label
)
const securityScanning = ref(false)
const securityTrustLabel = computed(() => {
  const rawTrusted = bookmark.value?.security?.trusted === true
  // 仅靠域名白名单命中的信任，按钮文案要说明撤的是域名白名单
  if (rawTrusted) return '取消信任'
  return security.value.trustedByDomain ? '取消域名信任' : '信任此站点'
})

const SEVERITY_LABELS = { critical: '高危', high: '高风险', medium: '中风险', low: '提示' }
function severityLabel(value) {
  return SEVERITY_LABELS[value] || '风险'
}

/** 安全分类中文芯片：后端 categories 为纯文本枚举 */
const SECURITY_CATEGORY_LABELS = {
  phishing: '钓鱼伪装',
  malware: '病毒木马',
  behavior: '恶意行为',
  intel: '威胁情报'
}
const securityCategoryChips = computed(() =>
  (security.value.categories || [])
    .filter((key) => SECURITY_CATEGORY_LABELS[key])
    .map((key) => ({ key, label: SECURITY_CATEGORY_LABELS[key] }))
)
/** 检出证据折叠：高危默认展开，疑点需手动展开 */
const signalsOpen = ref(false)
watch(
  () => [security.value.effectiveLevel, security.value.signals.length],
  ([level]) => {
    signalsOpen.value = level === 'danger'
  },
  { immediate: true }
)

async function scanSecurityNow() {
  const target = bookmark.value
  if (!target?.url || securityScanning.value) return
  const securitySettings = settings.settings.security || {}
  // 安全检测关闭时先询问并开启：否则后端只会跳过，用户看到「什么都没发生」
  if (securitySettings.enabled === false) {
    confirmAction(
      '站点安全检测当前处于关闭状态，是否立即开启并开始扫描？',
      async () => {
        const ok = await settings.save({ security: { ...securitySettings, enabled: true } })
        if (!ok) return
        await runSecurityScan(target)
      },
      { title: '开启安全检测', confirmText: '开启并扫描', danger: false }
    )
    return
  }
  await runSecurityScan(target)
}

async function runSecurityScan(target) {
  securityScanning.value = true
  try {
    const result = await window.api.invoke('security:scan', target.url, target.id)
    if (result?.error) {
      window.$toast?.(`安全扫描失败: ${result.error}`, 'warn')
      return
    }
    // 安全检测关闭时后端只返回 skipped：必须显式提示，不能显示成「扫描完成」
    if (result?.skipped === 'security-disabled') {
      window.$toast?.('站点安全检测已在设置中关闭，请先在设置中开启', 'warn')
      return
    }
    if (result?.security) {
      // recordOpen / 重载可能已替换对象：写回内存中的实时实例
      const live = bm.getById(target.id) || target
      applySiteInspection(live, { security: result.security })
      window.$toast?.('安全扫描完成', 'success')
    }
  } catch (err) {
    window.$toast?.(`安全扫描失败: ${err?.message || err}`, 'error')
  } finally {
    securityScanning.value = false
  }
}

async function toggleSecurityTrust() {
  const target = bookmark.value
  if (!target?.id) return
  const nextTrusted = !security.value.trusted
  // 取消信任时若命中域名白名单，必须发 domain 一次性清掉白名单与单书签标记，
  // 否则「书签已信任 + 域名已白名单」会残留一半，用户点一次「取消」后仍显示可信。
  const scope = securityTrustScope(security.value, nextTrusted)
  try {
    const result = await window.api.invoke('security:trust', target.id, nextTrusted, scope)
    if (result?.error) {
      window.$toast?.(result.error, 'error')
      return
    }
    if (result?.security) {
      const live = bm.getById(target.id) || target
      applySiteInspection(live, { security: result.security })
    }
    if (scope === 'domain') await settings.load()
    window.$toast?.(nextTrusted ? '已信任该站点' : '已取消信任', 'success')
  } catch (err) {
    window.$toast?.(`更新信任状态失败: ${err?.message || err}`, 'error')
  }
}
const hasSiteInfo = computed(() => {
  const info = site.value
  return !!(
    info.siteType ||
    info.summary ||
    info.capabilities.length ||
    info.techStack.length ||
    info.keywords.length ||
    info.rssUrl ||
    info.cdn ||
    info.generator ||
    info.lang ||
    info.author
  )
})
const autoInspecting = ref(false)

const nameplateStyle = computed(() => {
  const color = site.value.themeColor
  if (!color) return {}
  return {
    background: `linear-gradient(135deg, color-mix(in srgb, ${color} 26%, transparent), color-mix(in srgb, ${color} 8%, transparent))`,
    '--site-accent': color
  }
})

const domain = computed(() => {
  try {
    return new URL(bookmark.value?.url || '').hostname.replace(/^www\./, '')
  } catch {
    return ''
  }
})

/** 分类面包屑：父级 / 子级 */
const categoryPath = computed(() => {
  const id = bookmark.value?.categoryId
  if (!id) return '未分类'
  const names = []
  let cur = cats.byId[id]
  let guard = 0
  while (cur && guard < 12) {
    names.unshift(cur.name)
    cur = cur.parentId ? cats.byId[cur.parentId] : null
    guard += 1
  }
  return names.join(' / ') || '未分类'
})

const draftTitle = ref('')
const titleInput = ref(null)
const draftUrl = ref('')
const draftDescription = ref('')
const draftNotes = ref('')
const notePreview = ref(false)
const coverUrl = ref('')
const coverFit = ref('cover')
const coverLoaded = ref(false)
const imageFailed = ref(false)
const summaryExpanded = ref(false)
const whoisExpanded = ref(false)
const checking = ref(false)
/** 联网深度诊断进行中（与「再次检测」互不影响，可反复触发） */
const diagnosing = ref(false)
/** 多次检测历史折叠态 */
const historyOpen = ref(false)
const urlInvalid = ref(false)
const lastCode = ref(0)
const lastMs = ref(0)
const cleaning = ref(false)
const wayback = ref(null)
const waybackLoading = ref(false)
const offlineSaving = ref(false)
const refreshingServer = ref(false)
const credentials = ref([])
const credentialHost = ref('')
const revealed = ref({})
const notesEl = ref(null)
const richTried = new Set()
const related = computed(() => {
  const current = bookmark.value
  if (!current) return []
  const tags = new Set(current.tags || [])
  const host = domain.value
  return bm.bookmarks
    .filter((item) => item.id !== current.id && !item.recycled && !item.archived)
    .map((item) => {
      let score = 0
      for (const tag of item.tags || []) if (tags.has(tag)) score += 3
      if (host && domainOf(item.url) === host) score += 2
      if (current.categoryId && item.categoryId === current.categoryId) score += 1
      return { item, score }
    })
    .filter((entry) => entry.score > 0)
    .sort((a, b) => b.score - a.score)
    .slice(0, 4)
    .map((entry) => entry.item)
})

function domainOf(url) {
  try {
    return new URL(url).hostname.replace(/^www\./, '')
  } catch {
    return ''
  }
}

// `??` 而非 `||`：状态码 0（本地未启动 / 需代理 / 无响应）是有效值，
// 用 `||` 会回落成上一次的 200 OK，让用户误以为刚刚检测成功了。
const statusCode = computed(() => bookmark.value?.statusCode ?? lastCode.value)
const responseTime = computed(() => bookmark.value?.responseTime ?? lastMs.value)

/** 统一状态展示模型：与卡片 / 列表 / 表格 / 悬停卡同源 */
const statusView = computed(() => statusDisplayOf(bookmark.value || {}))
const statusLabel = computed(() => statusView.value.label)
const isDead = computed(() => (bookmark.value?.status || 'unknown') === 'dead')

/**
 * 历史轨迹里的状态文案。
 *
 * 必须用**该历史行自身**的 status + reason 构造，不能混入当前书签的 diagnosis：
 * 否则一行历史「已关闭」会被当前「已迁移」的 kind 渲染成「网址已转移」。
 * @param {{status:string, reason?:string}} row
 */
function statusLabelOf(row) {
  const status = typeof row === 'string' ? row : String(row?.status || 'unknown')
  const kind = typeof row === 'string' ? '' : String(row?.reason || '')
  return statusDisplayOf({ status: status || 'unknown', diagnosis: { kind } }).label
}

/** 历史检测通道文案 */
function viaLabel(via) {
  const map = { direct: '直连', proxy: '代理', local: '本地', whois: 'WHOIS', wayback: '快照' }
  return map[String(via || '').trim()] || '直连'
}

/** 历史原因文案：诊断 kind 映射为可读中文 */
function reasonLabel(reason) {
  const map = {
    ok: '正常',
    migrated: '网址已转移',
    'page-gone': '页面移除',
    page_gone: '页面移除',
    'domain-expired': '域名过期',
    domain_expired: '域名过期',
    'domain-parked': '域名停放',
    domain_parked: '域名停放',
    closed: '确认关闭',
    proxy_confirmed: '经代理可达',
    proxy_suspected: '疑似需代理',
    local_ok: '本地运行',
    local_offline: '本地未启动',
    unknown: '状态未知'
  }
  const key = String(reason || '').trim()
  return map[key] || key || '—'
}

function historyTime(at) {
  const ts = Number(at) || 0
  if (!ts) return '—'
  const date = new Date(ts)
  if (Number.isNaN(date.getTime())) return '—'
  return date.toLocaleTimeString('zh-CN', { hour12: false })
}

function compactCount(value) {
  const num = Number(value)
  if (!Number.isFinite(num)) return ''
  return num >= 1000 ? `${(num / 1000).toFixed(1)}k` : String(num)
}
const repoStars = computed(() => compactCount(bookmark.value?.repoMeta?.stars || 0))
const forkLabel = computed(() => compactCount(bookmark.value?.repoMeta?.forks || 0))

const HTTP_TEXT = {
  200: 'OK', 201: 'Created', 202: 'Accepted', 204: 'No Content',
  301: 'Moved Permanently', 302: 'Found', 303: 'See Other', 304: 'Not Modified',
  307: 'Temporary Redirect', 308: 'Permanent Redirect',
  400: 'Bad Request', 401: 'Unauthorized', 402: 'Payment Required', 403: 'Forbidden',
  404: 'Not Found', 405: 'Method Not Allowed', 406: 'Not Acceptable',
  407: 'Proxy Auth Required', 408: 'Request Timeout', 409: 'Conflict', 410: 'Gone',
  412: 'Precondition Failed', 413: 'Payload Too Large', 414: 'URI Too Long',
  415: 'Unsupported Media Type', 416: 'Range Not Satisfiable', 418: "I'm a Teapot",
  422: 'Unprocessable Entity', 425: 'Too Early', 426: 'Upgrade Required',
  428: 'Precondition Required', 429: 'Too Many Requests',
  431: 'Request Header Fields Too Large', 451: 'Unavailable For Legal Reasons',
  500: 'Internal Server Error', 501: 'Not Implemented', 502: 'Bad Gateway',
  503: 'Service Unavailable', 504: 'Gateway Timeout', 505: 'HTTP Version Not Supported',
  506: 'Variant Also Negotiates', 507: 'Insufficient Storage', 508: 'Loop Detected',
  510: 'Not Extended', 511: 'Network Authentication Required',
  520: 'Cloudflare Unknown Error', 521: 'Cloudflare Web Server Is Down',
  522: 'Cloudflare Connection Timed Out', 523: 'Cloudflare Origin Unreachable',
  524: 'Cloudflare A Timeout Occurred', 525: 'Cloudflare SSL Handshake Failed',
  526: 'Cloudflare Invalid SSL Certificate'
}

const httpLabel = computed(() => {
  const code = Number(statusCode.value)
  if (code > 0) return `${code} ${HTTP_TEXT[code] || ''}`.trim()
  return statusLabel.value
})

const httpTitle = computed(() => {
  const code = Number(statusCode.value)
  const msg = String(bookmark.value?.statusMessage || '').trim()
  if (code > 0) {
    const text = HTTP_TEXT[code] ? ` ${HTTP_TEXT[code]}` : ''
    return msg && !msg.includes(String(code)) ? `HTTP ${code}${text} · ${msg}` : `HTTP ${code}${text}`
  }
  return msg || statusLabel.value
})

const latencyLabel = computed(() => {
  const ms = Number(responseTime.value)
  return ms > 0 ? `${Math.round(ms)} ms` : '—'
})

const latencyTitle = computed(() => {
  const ms = Number(responseTime.value)
  return ms > 0 ? `响应耗时：${Math.round(ms)} ms` : '尚未测到响应耗时'
})

function pad2(value) {
  return String(value).padStart(2, '0')
}

function formatDateTime(value) {
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return ''
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`
}

function toDateOnly(value) {
  const text = String(value || '').trim()
  if (!text) return ''
  const date = new Date(text)
  if (Number.isNaN(date.getTime())) return text
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`
}

/** 紧凑检测时间：刚刚 / 5分钟前 / 23:25 / 11/23，72px 指标格内永不截断。 */
const checkedLabel = computed(() => {
  const ts = Number(bookmark.value?.statusCheckedAt) || 0
  if (!ts) return '尚未检测'
  const diff = Date.now() - ts
  if (diff < 60_000) return '刚刚'
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)}分钟前`
  const date = new Date(ts)
  const now = new Date()
  if (date.toDateString() === now.toDateString()) {
    return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`
  }
  return `${date.getMonth() + 1}/${date.getDate()}`
})

const checkedTitle = computed(() => {
  const ts = Number(bookmark.value?.statusCheckedAt) || 0
  return ts ? `最近检测：${formatDateTime(ts)}` : '尚未检测'
})

/** 失败 / 异常原因：HTTP 403 Forbidden · 连接超时 (5004ms)。 */
const diagnostic = computed(() => {
  const b = bookmark.value
  if (!b) return ''
  const state = b.status || 'unknown'
  if (state !== 'dead' && state !== 'warn') return ''
  const code = Number(b.statusCode) || 0
  const raw = String(b.statusMessage || '').trim()
  if (!code && !raw) return ''
  const head = code > 0 ? `HTTP ${code}${HTTP_TEXT[code] ? ` ${HTTP_TEXT[code]}` : ''}` : statusLabel.value
  let reason = raw
  if (/^HTTP \d+$/i.test(reason) || /^server error \(\d+\)$/i.test(reason)) {
    reason = /^server error/i.test(reason) ? '服务器错误' : ''
  }
  return reason ? `${head} · ${reason}` : head
})

/** 官方域名变更 / 普通重定向分别用不同标题 */
const redirectTitle = computed(() =>
  bookmark.value?.domainChanged ? '检测到官方域名变更' : '页面发生重定向'
)

const publicIp = computed(() => publicIpOf(bookmark.value))

const serverGeoLabel = computed(() => {
  const geo = bookmark.value?.geo
  if (!geo || typeof geo !== 'object') return ''
  const country = normalizeCountry(geo.country, geo.countryCode)
  return [country, geo.region, geo.city]
    .filter(Boolean)
    .filter((item, index, list) => list.indexOf(item) === index)
    .join(' · ')
})

const serverIsp = computed(() =>
  String(bookmark.value?.geo?.isp || bookmark.value?.geo?.org || '').trim()
)

const showFinalUrl = computed(() => {
  const b = bookmark.value
  if (!b?.finalUrl) return false
  return normalizeForCompare(b.finalUrl) !== normalizeForCompare(b.url)
})

/** 服务器与域名：只渲染有值的行，空字段不再堆 '-'. */
const serverRows = computed(() => {
  const b = bookmark.value
  if (!b) return []
  const rows = []
  if (publicIp.value) rows.push({ label: 'IP', value: publicIp.value, copyable: true })
  if (serverGeoLabel.value) rows.push({ label: '服务器位置', value: serverGeoLabel.value })
  if (serverIsp.value) rows.push({ label: '运营商', value: serverIsp.value })
  if (b.geo?.asn) rows.push({ label: 'ASN', value: String(b.geo.asn) })
  if (site.value.cdn) rows.push({ label: 'CDN', value: site.value.cdn })
  if (b.serverHeader) rows.push({ label: 'Server 头', value: String(b.serverHeader) })
  if (showFinalUrl.value) rows.push({ label: '最终地址', value: String(b.finalUrl), copyable: true })
  if (b.domainChanged || b.redirected) {
    rows.push({
      label: '官方地址',
      value: b.domainChanged ? (b.statusMessage || '已变更') : '存在跳转'
    })
  }
  return rows
})

/** 技术栈 / CDN / Generator 去重（忽略大小写），避免出现两个 Cloudflare。 */
const techChips = computed(() => {
  const seen = new Set()
  const out = []
  for (const item of [...site.value.techStack, site.value.cdn, site.value.generator]) {
    const text = String(item || '').trim()
    if (!text) continue
    const key = text.toLowerCase()
    if (seen.has(key)) continue
    seen.add(key)
    out.push(text)
  }
  return out
})

const hasWhois = computed(() => {
  const whois = bookmark.value?.whois
  return whois && typeof whois === 'object' && (whois.registrar || whois.expirationDate || whois.creationDate)
})

const whoisExpiryText = computed(() => toDateOnly(bookmark.value?.whois?.expirationDate))

/** 剩余天数动态基于当前时间计算，不依赖可能过期的静态字段。 */
const whoisDaysRemaining = computed(() => {
  const raw = bookmark.value?.whois?.expirationDate
  if (!raw) return null
  const expiry = new Date(raw).getTime()
  if (Number.isNaN(expiry)) return null
  return Math.ceil((expiry - Date.now()) / 86_400_000)
})

const isExpiringSoon = computed(
  () => whoisDaysRemaining.value != null && whoisDaysRemaining.value < 30
)

const whoisStatusText = computed(() => {
  const status = bookmark.value?.whois?.status
  return Array.isArray(status) ? status.join(' · ') : ''
})

const whoisNameServers = computed(() => {
  const servers = bookmark.value?.whois?.nameServers
  return Array.isArray(servers) ? servers.filter(Boolean).join(' · ') : String(servers || '')
})

const hasWhoisExtra = computed(() => {
  const whois = bookmark.value?.whois
  return !!(
    whois &&
    (whois.creationDate || whois.updatedDate || whois.registrant || whoisNameServers.value || whois.dnssec)
  )
})

const openCount = computed(() => Number(bookmark.value?.openCount) || 0)
const addedAtFull = computed(() => formatDateTime(bookmark.value?.addedAt))
const addedAtText = computed(() => toDateOnly(bookmark.value?.addedAt))
const lastOpenedFull = computed(() => formatDateTime(bookmark.value?.lastOpenedAt))
const lastOpenedText = computed(() => {
  const ts = Number(bookmark.value?.lastOpenedAt) || 0
  if (!ts) return ''
  const diff = Date.now() - ts
  if (diff < 60_000) return '刚刚'
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)}分钟前`
  const date = new Date(ts)
  return `${date.getMonth() + 1}/${date.getDate()}`
})

/** 官方地址变更提示条：只在新地址与当前 URL 实质不同时出现 */
const showRedirectBanner = computed(() => {
  const current = bookmark.value
  if (!current) return false
  if (!(current.redirected || current.domainChanged)) return false
  if (!current.finalUrl) return false
  return normalizeForCompare(current.finalUrl) !== normalizeForCompare(current.url)
})

function normalizeForCompare(raw) {
  try {
    const parsed = new URL(raw)
    const path = parsed.pathname.replace(/\/+$/, '') || '/'
    return `${parsed.protocol}//${parsed.host.toLowerCase()}${path}${parsed.search}`.toLowerCase()
  } catch {
    return String(raw || '').trim().toLowerCase()
  }
}

const coverStyle = computed(() => {
  let hue = 0
  for (const ch of domain.value) hue = (hue * 31 + ch.charCodeAt(0)) % 360
  return {
    '--cover-hue': hue,
    '--cover-hue-2': (hue + 42) % 360
  }
})

let titleTimer = null
let urlTimer = null
let descriptionTimer = null
let notesTimer = null
let descriptionDirty = false
let notesDirty = false
let titleDirty = false
let urlDirty = false
let syncing = false

/** 选中变化：重置草稿并加载封面 */
let lastSelectionKey = ''
let lastSelectionId = ''

/** 切走前落库未到防抖时间的简介 / 备注，避免 400–500ms 内输入丢失 */
function flushPendingEdits(id) {
  if (!id) return
  if (descriptionDirty) {
    clearTimeout(descriptionTimer)
    descriptionTimer = null
    descriptionDirty = false
    bm.update(id, { description: draftDescription.value.trim() }).catch(() => {})
  }
  if (notesDirty) {
    clearTimeout(notesTimer)
    notesTimer = null
    notesDirty = false
    bm.update(id, { notes: draftNotes.value }).catch(() => {})
  }
  // 标题 / URL 同样必须同步落盘：否则在防抖窗口内切换或卸载会丢用户编辑
  if (titleDirty) {
    clearTimeout(titleTimer)
    titleTimer = null
    titleDirty = false
    const value = draftTitle.value.trim()
    if (value) bm.update(id, { title: value }).catch(() => {})
  }
  if (urlDirty) {
    clearTimeout(urlTimer)
    urlTimer = null
    urlDirty = false
    const value = draftUrl.value.trim()
    // 与 flushUrl 同一判定：非法协议绝不能借「切走/卸载」静默写库
    if (value && isEditableHttpUrl(value)) bm.update(id, { url: value }).catch(() => {})
  }
  clearTimeout(titleTimer)
  clearTimeout(urlTimer)
}

/** 是否是可保存 / 可打开的 http(s) URL（切走时 flush、防抖提交、诊断动作共用） */
function isEditableHttpUrl(value) {
  const text = String(value || '').trim()
  if (!/^https?:\/\//i.test(text)) return false
  try {
    const parsed = new URL(text)
    return ['http:', 'https:'].includes(parsed.protocol) && !!parsed.hostname
  } catch {
    return false
  }
}

/** 选中 / URL 变化：单一入口重置草稿并加载封面、凭证、富媒体（防重入） */
watch(
  () => [bookmark.value?.id, bookmark.value?.url],
  async ([id, url]) => {
    const key = `${id || ''}|${url || ''}`
    if (key === lastSelectionKey) return
    lastSelectionKey = key
    flushPendingEdits(lastSelectionId)
    lastSelectionId = id || ''
    syncing = true
    draftTitle.value = bookmark.value?.title || ''
    draftUrl.value = bookmark.value?.url || ''
    draftDescription.value = bookmark.value?.description || ''
    draftNotes.value = bookmark.value?.notes || ''
    urlInvalid.value = false
    lastCode.value = 0
    lastMs.value = 0
    // 换书签必须收起历史：否则上一个书签展开的历史面板会套在新书签上
    historyOpen.value = false
    wayback.value = null
    revealed.value = {}
    summaryExpanded.value = false
    whoisExpanded.value = false
    syncing = false
    await Promise.all([loadCover(), loadCredentials()])
    enrichRichMeta()
    maybeAutoInspect(bookmark.value)
  },
  { immediate: true }
)

/** 选中即秒检：未检测 / 缺画像 / 缺位置 / 缺安全检测时自动请求全维站点信息 */
function shouldAutoInspect(target) {
  if (!target?.url) return false
  // 本地服务 / 需代理站点已有确定结论：反复探测只会空打本地端口或直连重试
  if (['local_ok', 'local_offline', 'proxy_required'].includes(target.status || '')) return false
  if (settings.settings.autoInspectOnSelect === false) return false
  const allowGeo = settings.settings.geoip?.allowOnlineFallback !== false
  const securityEnabled = settings.settings.security?.enabled !== false
  return (
    !target.status ||
    target.status === 'unknown' ||
    !target.siteInfo ||
    (allowGeo && !target.geo) ||
    // 存量书签：历史已检但从未做过安全检测时也要补扫
    (securityEnabled && !target.security?.checkedAt)
  )
}

function maybeAutoInspect(target) {
  if (!shouldAutoInspect(target)) return
  const targetId = target?.id
  autoInspecting.value = true
  const allowGeo = settings.settings.geoip?.allowOnlineFallback !== false
  enrichment
    .inspectBookmark(target, { includeWhois: true, includeGeo: allowGeo })
    .finally(() => {
      // 选中已切走时不要复位新书签的检测态
      if (bookmark.value?.id === targetId) autoInspecting.value = false
    })
}

watch(
  () => [bookmark.value?.status, bookmark.value?.siteInfo, bookmark.value?.lastEnrichedAt],
  () => {
    if (hasSiteInfo.value || (bookmark.value?.status && bookmark.value.status !== 'unknown')) {
      autoInspecting.value = false
    }
  }
)

/** 后台预览任务完成：previewHash 变化即重新读取封面 */
watch(
  () => bookmark.value?.previewHash,
  () => loadCover()
)

/**
 * 后端重新检测后 `statusCheckedAt` 会变：必须把本地缓存的 code / ms 复位，
 * 否则状态码变成 0（本地未启动 / 需代理）时会继续显示上一次的「200 OK」。
 */
watch(
  () => bookmark.value?.statusCheckedAt,
  (next, prev) => {
    if (next === prev) return
    const target = bookmark.value
    lastCode.value = Number(target?.statusCode) || 0
    lastMs.value = Number(target?.responseTime) || 0
  }
)

async function loadCover() {
  coverUrl.value = ''
  coverFit.value = 'cover'
  coverLoaded.value = false
  imageFailed.value = false
  const url = bookmark.value?.url
  if (!url) return
  // 已有预览缓存：无论是否缺 Geo/WHOIS 都先立即加载本地图片，绝不能被巡检判定拦住
  if (bookmark.value?.previewHash) {
    try {
      const entry = await ui.ensurePreview(url, {
        bookmarkId: bookmark.value?.id,
        priority: 10
      })
      // 快速切换书签时丢弃过期结果，避免旧图闪现在新条目上
      if (bookmark.value?.url !== url) return
      if (entry?.imageDataUrl) coverUrl.value = entry.imageDataUrl
    } catch {
      /* 降级为站点名片 */
    }
    return
  }
  // 选中即巡检时由巡检管线一并产图，避免同一 URL 重复抓取
  if (shouldAutoInspect(bookmark.value)) return
  try {
    const entry = await ui.ensurePreview(url, {
      bookmarkId: bookmark.value?.id,
      priority: 10
    })
    if (bookmark.value?.url !== url) return
    if (entry?.imageDataUrl) coverUrl.value = entry.imageDataUrl
  } catch {
    /* 降级为站点名片 */
  }
}

/** 依据后端 imageFit 与图片实测比例在 cover / contain 间自适应，方形 Logo 不再拦腰裁切。 */
function onCoverLoad(event) {
  coverLoaded.value = true
  const img = event?.target
  if (!img) return
  const width = Number(img.naturalWidth) || 0
  const height = Number(img.naturalHeight) || 0
  if (bookmark.value?.siteInfo?.imageFit === 'contain') {
    coverFit.value = 'contain'
    return
  }
  if (!width || !height) return
  coverFit.value = width <= 256 || width / height < 1.25 ? 'contain' : 'cover'
}

/** 一键复制 IP / 最终地址等短文本 */
async function copyText(value, label = '内容') {
  const text = String(value || '').trim()
  if (!text) return
  try {
    await navigator.clipboard.writeText(text)
    window.$toast?.(`${label}已复制`, 'success')
  } catch {
    window.$toast?.('复制失败，请手动选择文本', 'warn')
  }
}

/** 按需抓取 GitHub star / 视频时长 / PDF 类型（每个 URL 每次会话只尝试一次） */
async function enrichRichMeta() {
  const current = bookmark.value
  if (!current?.url || richTried.has(current.url)) return
  const isGithubRepo = /^https?:\/\/github\.com\/[^/]+\/[^/]+/i.test(current.url)
  const isVideo = /(youtube\.com\/watch|youtu\.be\/|bilibili\.com\/video)/i.test(current.url)
  if (current.richKind && (!isGithubRepo || current.repoMeta) && (!isVideo || current.videoDuration)) return
  richTried.add(current.url)
  try {
    const meta = await window.api.invoke('rich:meta', current.url)
    if (!meta || meta.error) {
      richTried.delete(current.url)
      return
    }
    const patch = { richKind: meta.kind }
    if (meta.repoMeta) patch.repoMeta = meta.repoMeta
    if (meta.videoDuration) patch.videoDuration = meta.videoDuration
    if (meta.kind === 'github' && meta.repoMeta?.description && !current.description) {
      patch.description = meta.repoMeta.description
    }
    await bm.update(current.id, patch)
  } catch {
    // 失败允许下次选中重试
    richTried.delete(current.url)
  }
}

function scheduleTitleSave() {
  if (syncing) return
  clearTimeout(titleTimer)
  titleDirty = true
  titleTimer = setTimeout(flushTitle, 300)
}

/** 简介：400ms 防抖后落库（空值允许清空） */
function scheduleDescriptionSave() {
  if (syncing) return
  clearTimeout(descriptionTimer)
  descriptionDirty = true
  descriptionTimer = setTimeout(() => {
    descriptionDirty = false
    descriptionTimer = null
    const current = bookmark.value
    if (!current) return
    const value = draftDescription.value.trim()
    if (value === (current.description || '')) return
    bm.update(current.id, { description: value }).catch(() => {})
  }, 400)
}

async function flushTitle() {
  clearTimeout(titleTimer)
  titleDirty = false
  const value = draftTitle.value.trim()
  if (!bookmark.value || !value || value === bookmark.value.title) return
  await bm.update(bookmark.value.id, { title: value })
}

function scheduleUrlSave() {
  if (syncing) return
  clearTimeout(urlTimer)
  urlDirty = true
  urlTimer = setTimeout(flushUrl, 600)
}

async function flushUrl() {
  clearTimeout(urlTimer)
  urlDirty = false
  let value = draftUrl.value.trim()
  if (!bookmark.value || value === bookmark.value.url) {
    urlInvalid.value = false
    return
  }
  // 自动剥离 utm_* / spm / ref 等追踪参数
  try {
    const result = await window.api.invoke('url:clean', value)
    if (result?.cleaned) value = result.cleaned
  } catch {
    /* 演示模式没有该通道时保持原值 */
  }
  let parsed
  try {
    parsed = new URL(value)
  } catch {
    urlInvalid.value = true
    return
  }
  if (!['http:', 'https:'].includes(parsed.protocol)) {
    urlInvalid.value = true
    return
  }
  urlInvalid.value = false
  if (value !== draftUrl.value) draftUrl.value = value
  await bm.update(bookmark.value.id, { url: value })
}

function showQr() {
  if (!bookmark.value) return
  overlay.open('qr', { url: bookmark.value.url, title: bookmark.value.title })
}

function openReader() {
  if (!bookmark.value) return
  overlay.open('reader', {
    bookmarkId: bookmark.value.id,
    url: bookmark.value.url,
    title: bookmark.value.title
  })
}

async function cleanUrl() {
  if (!bookmark.value || cleaning.value) return
  cleaning.value = true
  try {
    const result = await window.api.invoke('url:resolve', bookmark.value.url)
    if (result?.error) {
      window.$toast?.(result.error, 'warn')
      return
    }
    const next = result.finalUrl || result.cleaned || bookmark.value.url
    if (next === bookmark.value.url) {
      window.$toast?.('链接已是最简形式', 'info')
      return
    }
    await bm.update(bookmark.value.id, { url: next })
    draftUrl.value = next
    window.$toast?.(result.redirected ? '已跟踪重定向并净化链接' : '已剥离追踪参数', 'success')
  } catch {
    window.$toast?.('当前环境不支持链接净化', 'warn')
  } finally {
    cleaning.value = false
  }
}

async function lookupWayback() {
  if (!bookmark.value || waybackLoading.value) return
  waybackLoading.value = true
  try {
    const result = await window.api.invoke('wayback:lookup', bookmark.value.url)
    if (result?.error) {
      window.$toast?.(result.error, 'warn')
      return
    }
    wayback.value = result
    if (!result?.available) window.$toast?.('未找到可用的历史快照', 'info')
  } catch {
    window.$toast?.('当前环境无法访问互联网档案馆', 'warn')
  } finally {
    waybackLoading.value = false
  }
}

function openWayback() {
  if (!wayback.value?.snapshotUrl) return
  // 走统一打开入口：快照地址本身无风险画像，不会触发拦截，但杜绝旁路直调
  actions.openExternal({ url: wayback.value.snapshotUrl })
}

async function replaceWithWayback() {
  if (!bookmark.value || !wayback.value?.snapshotUrl) return
  // 换成快照地址后，旧的「已关闭 / 已迁移」结论与建议地址都不再成立
  await bm.update(bookmark.value.id, {
    url: wayback.value.snapshotUrl,
    status: 'ok',
    diagnosis: null,
    suggestedUrl: null
  })
  draftUrl.value = wayback.value.snapshotUrl
  window.$toast?.('已替换为互联网档案馆快照', 'success')
}

/** 把互联网档案馆快照的正文离线存入本地，之后按 R 可直接阅读。 */
async function archiveWayback() {
  if (!bookmark.value || !wayback.value?.snapshotUrl || offlineSaving.value) return
  offlineSaving.value = true
  try {
    const result = await window.api.invoke(
      'article:fetch',
      bookmark.value.id,
      wayback.value.snapshotUrl
    )
    if (result?.error) {
      window.$toast?.(result.error, 'warn')
      return
    }
    window.$toast?.('快照正文已离线保存，按 R 即可阅读', 'success')
  } catch {
    window.$toast?.('离线保存失败，请稍后重试', 'warn')
  } finally {
    offlineSaving.value = false
  }
}

async function loadCredentials() {
  credentials.value = []
  credentialHost.value = ''
  const host = domain.value
  if (!host) return
  try {
    const list = await window.api.invoke('cred:list')
    const matched = Object.entries(list || {}).find(
      ([key]) => key === host || host.endsWith('.' + key) || key.endsWith('.' + host)
    )
    if (matched) {
      credentialHost.value = matched[0]
      credentials.value = matched[1]
    }
  } catch {
    credentials.value = []
  }
}

function openCredentials() {
  overlay.open('credential', {
    onCancel: () => {
      loadCredentials()
    }
  })
}

async function revealCredential(cred) {
  const host = credentialHost.value || domain.value
  if (!host || !cred?.id) return
  if (revealed.value[cred.id]) {
    const next = { ...revealed.value }
    delete next[cred.id]
    revealed.value = next
    return
  }
  try {
    const result = await window.api.invoke('cred:reveal', host, cred.id)
    if (typeof result === 'string') {
      revealed.value = { ...revealed.value, [cred.id]: result }
    }
  } catch {
    window.$toast?.('当前环境无法解密凭证', 'warn')
  }
}

function onNotesClick(event) {
  // Markdown 外链必须走系统浏览器：裸 WebView2 子窗口会脱离应用安全拦截
  const anchor = event.target?.closest?.('a[href]')
  if (anchor) {
    event.preventDefault()
    const href = anchor.getAttribute('href') || ''
    if (/^https?:\/\//i.test(href)) window.api.invoke('browser:open', href)
    return
  }
  const target = event.target?.closest?.('[data-wiki]')
  if (!target) return
  event.preventDefault()
  const title = target.getAttribute('data-wiki')
  const found = bm.bookmarks.find((item) => item.title === title && !item.recycled)
  if (found) wb.selectOne(found.id)
  else window.$toast?.(`未找到「${title}」`, 'info')
}

async function saveCategory(id) {
  if (!bookmark.value) return
  await bm.update(bookmark.value.id, { categoryId: id || null }, { isManual: !!id })
}

async function saveTags(tags) {
  if (!bookmark.value) return
  await bm.update(bookmark.value.id, { tags })
}

function scheduleSaveNotes() {
  if (!bookmark.value) return
  const id = bookmark.value.id
  clearTimeout(notesTimer)
  notesDirty = true
  notesTimer = setTimeout(() => {
    notesDirty = false
    notesTimer = null
    bm.update(id, { notes: draftNotes.value }).catch(() => {})
  }, 500)
}

const renderedNotes = computed(() => renderMarkdown(draftNotes.value))

async function recheck() {
  const target = bookmark.value
  if (!target || checking.value) return
  checking.value = true
  const started = performance.now()
  const bookmarkId = target.id
  const bookmarkUrl = target.url
  try {
    const result = await window.api.invoke('validate:one', bookmarkUrl)
    if (result && !result.error) {
      lastCode.value = result.code || 0
      lastMs.value = Number(result.ms) || Math.round(performance.now() - started)
      // 补丁构造集中在纯函数里：恢复「正常」时要清旧横幅、但必须保留历史轨迹
      const patch = recheckPatchOf(target, result, { elapsedMs: Math.round(performance.now() - started) })
      await bm.update(bookmarkId, patch)
      // 状态码为 0（本地未启动 / 需代理）时不能回退显示上一次的 200 OK
      lastCode.value = Number(patch.statusCode) || 0
    } else {
      window.$toast?.(result?.error || '检测失败', 'error')
    }
  } catch {
    // 浏览器演示模式没有真实网络通道，给出可读提示而不是未处理拒绝
    window.$toast?.('当前环境不支持链接检测', 'warn')
  } finally {
    checking.value = false
  }
}

// ---- 联网深度诊断 + 多次检测历史 ----

/** 检测计数文案：`已检测 3 次 · 连续失败 2 次` */
const checkCountLabel = computed(() => {
  const attempts = Number(bookmark.value?.checkAttempts) || 0
  const failures = Number(bookmark.value?.consecutiveFailures) || 0
  if (attempts <= 0 && failures <= 0) return ''
  const parts = []
  if (attempts > 0) parts.push(`已检测 ${attempts} 次`)
  if (failures > 0) parts.push(`连续失败 ${failures} 次`)
  return parts.join(' · ')
})

/** 最近 5 次历史轨迹（后端已裁剪，这里只做安全归一化） */
const diagnosisHistory = computed(() => {
  const list = bookmark.value?.diagnosis?.history
  if (!Array.isArray(list)) return []
  return list
    .filter((row) => row && typeof row === 'object')
    .slice(-5)
    .map((row) => ({
      at: Number(row.at) || 0,
      status: String(row.status || 'unknown'),
      code: Number(row.code) || 0,
      ms: Number(row.ms) || 0,
      via: String(row.via || ''),
      reason: String(row.reason || '')
    }))
})

/** 诊断结论横幅：只在有非 ok 结论时展示，动作按钮直接可执行 */
const diagnosisBanner = computed(() => diagnosisBannerOf(bookmark.value))

/** 打开诊断建议地址 / Wayback 快照：走与书签同一套安全校验通道 */
function openSafeUrl(raw) {
  const text = String(raw || '').trim()
  if (!isEditableHttpUrl(text)) {
    window.$toast?.('该地址不是可打开的网页链接', 'warn')
    return
  }
  // 复用 useBookmarkActions.openExternal：危险站点会先弹安全警告，绝不静默放行
  actions.openExternal({ url: text })
}

/** 执行诊断横幅上的动作 */
async function runDiagnosisAction(id) {
  const current = bookmark.value
  if (!current) return
  const diagnosis = current.diagnosis || {}
  // 顶层 suggestedUrl 是历史落库字段，diagnosis 里可能没有：必须两处都看
  const suggestedUrl = String(diagnosis.suggestedUrl || current.suggestedUrl || '').trim()
  if (id === 'updateToSuggested') {
    if (!isEditableHttpUrl(suggestedUrl)) {
      window.$toast?.('建议地址无效', 'warn')
      return
    }
    await bm.update(current.id, {
      url: suggestedUrl,
      status: 'ok',
      statusMessage: '已更新为建议地址',
      redirected: false,
      domainChanged: false,
      titleChanged: false,
      statusCheckedAt: Date.now(),
      // 换到新地址后，旧的「已迁移 / 已关闭」结论必须立即撤掉
      diagnosis: null,
      suggestedUrl: null
    })
    draftUrl.value = suggestedUrl
    window.$toast?.('已更新为建议地址', 'success')
    return
  }
  if (id === 'openSuggested') return openSafeUrl(suggestedUrl)
  if (id === 'openWayback') return openSafeUrl(diagnosis.waybackUrl)
  if (id === 'openProxySettings') {
    overlay.closeAll()
    router.push({ path: '/settings', query: { section: 'proxy' } })
    return
  }
  if (id === 'diagnoseAgain' || id === 'probeAgain') return diagnoseLink()
}

/** 联网深度诊断：多轮实测 + 迁移 / 停放 / 域名过期 / Wayback 核验，可反复执行 */
async function diagnoseLink() {
  const target = bookmark.value
  if (!target || diagnosing.value) return
  diagnosing.value = true
  try {
    const result = await window.api.invoke('link:diagnose', target.url, target.id, { attempts: 2, preferProxy: true })
    if (!result || result.error) {
      window.$toast?.(result?.error || '诊断失败', 'error')
      return
    }
    const patch = {}
    for (const key of [
      'status', 'statusCode', 'responseTime', 'statusMessage', 'statusCheckedAt',
      'finalUrl', 'remoteTitle', 'diagnosis', 'checkAttempts', 'consecutiveFailures',
      'suggestedUrl', 'lastEnrichedAt'
    ]) {
      if (Object.prototype.hasOwnProperty.call(result, key)) patch[key] = result[key]
    }
    // 后端 `link:diagnose` 已完成落库与事件广播：前端只把结果并回内存，
    // 不再 `bm.update` —— 否则会双写 SQLite 并污染 Ctrl+Z 撤销栈。
    const live = bm.getById(target.id) || target
    applySiteInspection(live, patch)
    lastCode.value = Number(result.statusCode ?? result.code) || 0
    lastMs.value = Number(result.responseTime ?? result.ms) || 0
    const view = statusDisplayOf({ ...target, ...patch })
    window.$toast?.(`诊断完成：${view.label}`, view.tone === 'dead' ? 'warn' : 'success')
  } catch {
    window.$toast?.('当前环境不支持联网诊断', 'warn')
  } finally {
    diagnosing.value = false
  }
}

/** 「一键更新为新地址」：把官方最终地址写回 URL 并清除跳转标记与旧诊断结论 */
async function applyFinalUrl() {
  const current = bookmark.value
  if (!current?.finalUrl) return
  await bm.update(current.id, {
    url: current.finalUrl,
    status: 'ok',
    statusMessage: '已更新为官方新地址',
    redirected: false,
    domainChanged: false,
    titleChanged: false,
    // 地址已换新：旧的「已迁移 / 已关闭」横幅必须同时撤掉
    diagnosis: null,
    suggestedUrl: null
  })
  draftUrl.value = current.finalUrl
  window.$toast?.('已更新为官方新地址', 'success')
}

/** 忽略本次官方地址变更：保留旧 URL，清除提示与旧诊断结论 */
async function ignoreRedirect() {
  const current = bookmark.value
  if (!current) return
  await bm.update(current.id, {
    status: 'ok',
    statusMessage: '',
    redirected: false,
    domainChanged: false,
    finalUrl: null,
    diagnosis: null,
    suggestedUrl: null
  })
}

/** 同步远端标题 */
async function syncRemoteTitle() {
  const current = bookmark.value
  if (!current?.remoteTitle) return
  await bm.update(current.id, { title: current.remoteTitle, titleChanged: false })
  draftTitle.value = current.remoteTitle
  window.$toast?.('已同步远端标题', 'success')
}

/** 全面刷新：走与「选中秒检」相同的全维巡检管线，force 绕过会话冷却 */
async function refreshSiteInfo() {
  const current = bookmark.value
  if (!current || refreshingServer.value) return
  refreshingServer.value = true
  autoInspecting.value = true
  try {
    const result = await enrichment.inspectBookmark(current, {
      force: true,
      includeWhois: true,
      includeGeo: settings.settings.geoip?.allowOnlineFallback !== false
    })
    if (result) window.$toast?.('站点信息已全面刷新', 'success')
  } finally {
    refreshingServer.value = false
    autoInspecting.value = false
  }
}

/** 复制站点 RSS 地址 */
async function copyRss() {
  const url = site.value.rssUrl
  if (!url) return
  try {
    await navigator.clipboard.writeText(url)
    window.$toast?.('RSS 地址已复制', 'success')
  } catch {
    window.$toast?.('复制失败，请手动选择地址', 'warn')
  }
}

function isKeywordTagged(keyword) {
  const tags = bookmark.value?.tags || []
  return tags.some((tag) => String(tag).toLowerCase() === String(keyword).toLowerCase())
}

/** 站点关键词一键加为书签标签 */
async function addKeywordTag(keyword) {
  const current = bookmark.value
  if (!current || !keyword) return
  if (isKeywordTagged(keyword)) {
    window.$toast?.(`标签「${keyword}」已存在`, 'info')
    return
  }
  await saveTags([...(current.tags || []), keyword])
  window.$toast?.(`已添加标签「${keyword}」`, 'success')
}

async function toggleStar() {
  if (!bookmark.value) return
  await bm.update(bookmark.value.id, { pinned: !bookmark.value.pinned })
}

async function toggleReading() {
  if (!bookmark.value) return
  const next = bookmark.value.readStatus === 'reading' ? '' : 'reading'
  await bm.setReadStatus(bookmark.value.id, next)
  window.$toast?.(next === 'reading' ? '已加入稍后阅读' : '已移出稍后阅读', 'success')
}

function afterAction() {
  wb.clearSelection()
}

/** 回收站：还原当前书签 */
async function restoreRecycled() {
  const b = bookmark.value
  if (!b) return
  if (await bm.restore(b.id)) {
    window.$toast?.('已还原书签', 'success')
    wb.clearSelection()
  }
}

/** 回收站：彻底删除（不可恢复，必须应用内确认） */
function deleteRecycled() {
  const b = bookmark.value
  if (!b) return
  confirmAction(
    `永久删除书签「${b.title || b.url}」？\n\n此操作不可恢复。`,
    async () => {
      const r = await window.api.invoke('bm:delete', b.id)
      if (r && r.error) {
        window.$toast?.(`永久删除失败: ${r.error}`, 'error')
        return
      }
      bm.bookmarks = bm.bookmarks.filter((x) => x.id !== b.id)
      // 永久删除后同步剪除撤销记录，避免 Ctrl+Z 指向已不存在的书签
      bm.pruneUndoForIds([b.id])
      wb.clearSelection()
      window.$toast?.('已永久删除', 'info')
    },
    { title: '永久删除', confirmText: '永久删除' }
  )
}

/** 右键「编辑书签」：聚焦检视面板顶部标题输入框 */
function focusTitleSection() {
  nextTick(() => {
    titleInput.value?.focus?.()
    titleInput.value?.select?.()
  })
}

/** 右键「查看服务器 / WHOIS」：滚动到右侧服务器区块（尊重系统减少动态效果设置） */
function focusServerSection() {
  nextTick(() => {
    const el = document.querySelector('.wb-server-section')
    const reduce = window.matchMedia?.('(prefers-reduced-motion: reduce)')?.matches === true
    el?.scrollIntoView?.({ behavior: reduce ? 'auto' : 'smooth', block: 'center' })
  })
}

/** 按需生成预览完成后刷新封面 */
function onPreviewUpdated(event) {
  if (event?.detail?.url !== bookmark.value?.url) return
  loadCover()
}

onMounted(() => {
  window.addEventListener('bm:focus-server', focusServerSection)
  window.addEventListener('bm:focus-title', focusTitleSection)
  window.addEventListener('preview-updated', onPreviewUpdated)
})

/** 归档 / 取消归档：在归档集合中点击即恢复 */
async function toggleArchive() {
  const b = bookmark.value
  if (!b) return
  if (b.archived) await actions.unarchive(b)
  else await actions.archive(b)
  afterAction()
}

// 卸载时先落盘未保存的标题 / URL / 简介 / 备注，再清理计时器与监听
onUnmounted(() => {
  flushPendingEdits(lastSelectionId || bookmark.value?.id || '')
  clearTimeout(titleTimer)
  clearTimeout(urlTimer)
  clearTimeout(descriptionTimer)
  clearTimeout(notesTimer)
  window.removeEventListener('bm:focus-server', focusServerSection)
  window.removeEventListener('bm:focus-title', focusTitleSection)
  window.removeEventListener('preview-updated', onPreviewUpdated)
})
</script>

<style scoped>
.wb-redirect {
  margin: 10px 12px 0;
  padding: 10px 12px;
  border: 1px solid color-mix(in srgb, var(--status-warn) 46%, transparent);
  border-radius: 10px;
  background: color-mix(in srgb, var(--status-warn) 12%, var(--surface-base));
}

.wb-redirect__head {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--status-warn);
  font-size: 12.5px;
}

.wb-redirect__msg {
  margin-top: 5px;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.45;
}

.wb-redirect__url {
  display: block;
  margin-top: 5px;
  padding: 3px 6px;
  border-radius: 6px;
  background: var(--surface-subtle);
  color: var(--text-primary);
  font-size: 11px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-redirect__actions {
  display: flex;
  gap: 8px;
  margin-top: 8px;
}

.wb-title-change {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: -4px;
  padding: 5px 8px;
  border-radius: 8px;
  background: var(--surface-subtle);
  color: var(--text-secondary);
  font-size: 11.5px;
}

.wb-whois {
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px dashed var(--divider);
  display: grid;
  gap: 5px;
}

.wb-whois__row {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
}

.wb-whois__row > span {
  flex: 0 0 54px;
  color: var(--text-tertiary);
}

.wb-whois__row > b {
  flex: 1;
  min-width: 0;
  font-weight: 500;
  color: var(--text-primary);
}

.wb-whois__expiry--warn {
  color: var(--status-dead) !important;
  font-weight: 600 !important;
}

.wb-kv b[data-warn="true"] {
  color: var(--status-warn);
}

/* 选中即秒检的轻量状态条 */
.wb-inspecting-bar {
  display: flex;
  align-items: center;
  gap: 7px;
  margin: 8px 12px 0;
  padding: 5px 9px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--accent-500) 10%, transparent);
  color: var(--text-secondary);
  font-size: 11.5px;
}

.wb-inspecting-bar__dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--accent-500);
  animation: wb-inspect-pulse 1.4s ease-in-out infinite;
}

@keyframes wb-inspect-pulse {
  0%, 100% { opacity: 0.35; transform: scale(0.9); }
  50% { opacity: 1; transform: scale(1.15); }
}

/* 无封面时的站点名片（右侧检视面板） */
.wb-cover__nameplate {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 8px;
  padding: 18px 14px 12px;
  background: linear-gradient(
    135deg,
    hsl(var(--cover-hue, 220) 52% 90% / 0.92),
    hsl(var(--cover-hue-2, 260) 48% 84% / 0.88)
  );
  overflow: hidden;
}

html.dark .wb-cover__nameplate {
  background: linear-gradient(
    135deg,
    hsl(var(--cover-hue, 220) 32% 26% / 0.94),
    hsl(var(--cover-hue-2, 260) 34% 19% / 0.92)
  );
}

.wb-cover__site-head {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}

.wb-cover__site-name {
  font-size: 15px;
  font-weight: 700;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-cover__site-meta {
  display: flex;
  align-items: center;
  gap: 5px;
  margin-top: 3px;
  flex-wrap: wrap;
}

.wb-cover__site-type,
.wb-cover__site-tech {
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--site-accent, var(--accent-500)) 20%, transparent);
  color: color-mix(in srgb, var(--site-accent, var(--accent-500)) 72%, var(--text-primary));
  font-size: 10.5px;
  line-height: 17px;
}

.wb-cover__site-summary {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.wb-cover__site-scan {
  position: absolute;
  top: 8px;
  left: 12px;
  padding: 1px 7px;
  border-radius: 999px;
  background: rgba(10, 12, 18, 0.55);
  color: #fff;
  font-size: 10.5px;
  animation: wb-inspect-pulse 1.6s ease-in-out infinite;
}

.wb-cover__nameplate[data-loading="true"]::after {
  content: "";
  position: absolute;
  inset: 0;
  background: linear-gradient(
    100deg,
    transparent 20%,
    rgba(255, 255, 255, 0.28) 50%,
    transparent 80%
  );
  transform: translateX(-100%);
  animation: wb-inspect-shimmer 1.8s linear infinite;
  pointer-events: none;
}

@keyframes wb-inspect-shimmer {
  to { transform: translateX(100%); }
}

/* 站点概览 */
.wb-site-overview__kv {
  margin-top: 2px;
}

.wb-site-chip-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px;
  margin-top: 8px;
}

.wb-site-chip-row__label {
  color: var(--text-tertiary);
  font-size: 11px;
}

.wb-site-chip {
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--surface-subtle);
  color: var(--text-secondary);
  font-size: 11px;
  line-height: 17px;
}

.wb-site-chip--tech {
  background: color-mix(in srgb, var(--accent-500) 10%, transparent);
  color: color-mix(in srgb, var(--accent-500) 70%, var(--text-primary));
}

.wb-site-chip--action {
  border: 1px solid color-mix(in srgb, var(--accent-500) 36%, transparent);
  background: color-mix(in srgb, var(--accent-500) 12%, transparent);
  color: var(--accent-500);
  cursor: pointer;
}

.wb-site-keyword {
  padding: 2px 8px;
  border-radius: 999px;
  border: 1px dashed var(--stroke-subtle);
  background: transparent;
  color: var(--text-secondary);
  font-size: 11px;
  line-height: 17px;
  cursor: pointer;
}

.wb-site-keyword:hover {
  border-color: color-mix(in srgb, var(--accent-500) 46%, transparent);
  color: var(--accent-500);
}

.wb-site-keyword[data-on="true"] {
  border-style: solid;
  border-color: color-mix(in srgb, var(--accent-500) 46%, transparent);
  background: color-mix(in srgb, var(--accent-500) 12%, transparent);
  color: var(--accent-500);
}

/* 封面智能适配：方形 / 竖版 Logo 居中留白，绝不拦腰裁切 */
.wb-cover__img {
  opacity: 0;
  transition: opacity var(--dur-base) var(--ease-standard);
}

.wb-cover__img[data-loaded="true"] {
  opacity: 1;
}

.wb-cover__img[data-fit="contain"] {
  object-fit: contain;
  padding: 14px;
  background: color-mix(in srgb, var(--site-accent, var(--accent-500)) 8%, var(--surface-base));
}

/* 站点名与摘要：封面之外始终可见 */
.wb-site-intro {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 8px 10px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 9px;
  background: var(--surface-subtle);
}

.wb-site-intro__head {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.wb-site-intro__name {
  min-width: 0;
  font-size: 13px;
  font-weight: 600;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.wb-site-intro__type {
  flex-shrink: 0;
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-500) 13%, transparent);
  color: color-mix(in srgb, var(--accent-500) 72%, var(--text-primary));
  font-size: 10.5px;
  line-height: 16px;
}

.wb-site-intro__summary {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12px;
  line-height: 1.5;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
  cursor: pointer;
}

.wb-site-intro__summary[data-expanded="true"] {
  display: block;
  -webkit-line-clamp: initial;
}

/* 异常诊断条 */
.wb-diag {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  margin-top: 6px;
  padding: 6px 8px;
  border: 1px solid color-mix(in srgb, var(--status-warn) 40%, transparent);
  border-radius: 8px;
  background: color-mix(in srgb, var(--status-warn) 10%, transparent);
  color: var(--text-secondary);
  font-size: 11.5px;
  line-height: 1.4;
}

.wb-diag[data-status="dead"] {
  border-color: color-mix(in srgb, var(--status-dead) 40%, transparent);
  background: color-mix(in srgb, var(--status-dead) 10%, transparent);
}

.wb-diag > svg {
  flex-shrink: 0;
  margin-top: 1px;
  color: var(--status-warn);
}

.wb-diag[data-status="dead"] > svg {
  color: var(--status-dead);
}

.wb-diag__text {
  min-width: 0;
  word-break: break-word;
}

/* IP / 最终地址一键复制 */
.wb-kv__copy {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.wb-copy-mini {
  flex-shrink: 0;
  padding: 0 5px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 5px;
  background: transparent;
  color: var(--text-tertiary);
  font-size: 10.5px;
  line-height: 16px;
  cursor: pointer;
}

.wb-copy-mini:hover {
  border-color: color-mix(in srgb, var(--accent-500) 46%, transparent);
  color: var(--accent-500);
}

/* WHOIS 扩展信息 */
.wb-whois__toggle {
  margin-top: 6px;
  font-size: 11.5px;
}

.wb-whois__extra {
  display: flex;
  flex-direction: column;
  gap: 5px;
  margin-top: 6px;
  padding-top: 6px;
  border-top: 1px dashed var(--stroke-subtle);
}

/* 底部元数据统计条 */
.wb-inspector__stats {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px 10px;
  padding: 8px 10px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 9px;
  background: var(--surface-subtle);
}

.wb-inspector__stat {
  color: var(--text-tertiary);
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

/* 检视栏微交互：链接 / 关键词 / 相关项 / 分段按钮 / 输入区统一缓动 */
.wb-inspector__link,
.wb-site-keyword,
.wb-site-chip--action,
.wb-related__item,
.wb-segment__btn,
.wb-action-chip,
.wb-whois__toggle,
.wb-copy-mini {
  transition: color var(--dur-fast) var(--ease-standard),
    background-color var(--dur-fast) var(--ease-standard),
    border-color var(--dur-fast) var(--ease-standard),
    box-shadow var(--dur-fast) var(--ease-standard),
    transform var(--dur-fast) var(--ease-spring);
}

.wb-related__item:hover {
  transform: translateX(2px);
}

.wb-notes {
  transition: border-color var(--dur-fast) var(--ease-standard),
    box-shadow var(--dur-fast) var(--ease-standard);
}
/* ---- 安全与行为检测证据面板 ---- */
.wb-security {
  margin: 8px 10px 10px;
  padding: 9px 10px;
  border: 1px solid var(--stroke-subtle);
  border-radius: 10px;
  background: var(--surface-subtle);
}
.wb-security[data-level="safe"] {
  border-color: color-mix(in srgb, var(--status-ok) 26%, var(--stroke-subtle));
  background: color-mix(in srgb, var(--status-ok) 6%, var(--surface-subtle));
}
.wb-security[data-level="caution"] {
  border-color: color-mix(in srgb, var(--status-warn) 32%, var(--stroke-subtle));
  background: color-mix(in srgb, var(--status-warn) 7%, var(--surface-subtle));
}
.wb-security[data-level="danger"] {
  border-color: color-mix(in srgb, var(--status-dead) 36%, var(--stroke-subtle));
  background: color-mix(in srgb, var(--status-dead) 7%, var(--surface-subtle));
}
.wb-security[data-level="trusted"] {
  border-color: var(--stroke-subtle);
  background: var(--surface-subtle);
}
.wb-security__head {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.wb-security__icon {
  width: 22px;
  height: 22px;
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: 7px;
  color: var(--text-tertiary);
  background: var(--surface-hover);
}
.wb-security__icon[data-level="safe"] {
  color: var(--status-ok);
  background: color-mix(in srgb, var(--status-ok) 14%, transparent);
}
.wb-security__icon[data-level="caution"] {
  color: var(--status-warn);
  background: color-mix(in srgb, var(--status-warn) 16%, transparent);
}
.wb-security__icon[data-level="danger"] {
  color: var(--status-dead);
  background: color-mix(in srgb, var(--status-dead) 16%, transparent);
}
.wb-security__icon[data-level="trusted"] {
  color: var(--text-tertiary);
  background: var(--surface-hover);
}
.wb-security__title {
  font-size: 12.5px;
  font-weight: 650;
  color: var(--text-primary);
  white-space: nowrap;
}
.wb-security__badge {
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--surface-hover);
  color: var(--text-tertiary);
  font-size: 10.5px;
  font-weight: 600;
  white-space: nowrap;
}
.wb-security__badge[data-level="safe"] {
  background: color-mix(in srgb, var(--status-ok) 16%, transparent);
  color: var(--status-ok);
}
.wb-security__badge[data-level="caution"] {
  background: color-mix(in srgb, var(--status-warn) 18%, transparent);
  color: var(--status-warn);
}
.wb-security__badge[data-level="danger"] {
  background: color-mix(in srgb, var(--status-dead) 18%, transparent);
  color: var(--status-dead);
}
.wb-security__badge[data-level="trusted"] {
  background: var(--surface-hover);
  color: var(--text-tertiary);
}
.wb-security__score {
  font-family: var(--font-mono);
  font-size: 11px;
  color: var(--text-secondary);
}
.wb-security__time {
  margin-left: auto;
  font-size: 10.5px;
  color: var(--text-tertiary);
  white-space: nowrap;
}
.wb-security__summary {
  margin: 7px 0 0;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text-secondary);
  word-break: break-word;
}
.wb-security__categories {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  margin-top: 6px;
}
.wb-security__category {
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-500) 12%, transparent);
  color: color-mix(in srgb, var(--accent-500) 72%, var(--text-primary));
  font-size: 10.5px;
  font-weight: 600;
}

.wb-security__toggle {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  margin-top: 7px;
  padding: 0;
  border: none;
  background: transparent;
  color: var(--text-tertiary);
  font-size: 11px;
  cursor: pointer;
  transition: color var(--dur-fast) var(--ease-standard);
}
.wb-security__toggle:hover {
  color: var(--text-primary);
}
.wb-security__chevron {
  transition: transform var(--dur-fast) var(--ease-standard);
}
.wb-security__chevron.is-open {
  transform: rotate(90deg);
}
.wb-security__sources {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
  margin-top: 6px;
}
.wb-security__source {
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--status-dead) 12%, transparent);
  color: var(--status-dead);
  font-size: 10.5px;
}
.wb-security__source--cloud {
  background: color-mix(in srgb, var(--accent-sky) 14%, transparent);
  color: var(--accent-sky);
}
.wb-security__signals {
  list-style: none;
  margin: 7px 0 0;
  padding: 0;
  max-height: 168px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 5px;
}
.wb-security__signal {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  padding: 5px 6px;
  border-radius: 7px;
  background: var(--surface-base);
}
.wb-security__severity {
  flex: 0 0 auto;
  padding: 1px 5px;
  border-radius: 999px;
  background: var(--surface-hover);
  color: var(--text-secondary);
  font-size: 10px;
}
.wb-security__severity[data-severity="critical"] {
  background: color-mix(in srgb, var(--status-dead) 14%, transparent);
  color: var(--status-dead);
}
.wb-security__severity[data-severity="high"] {
  background: color-mix(in srgb, var(--status-warn) 14%, transparent);
  color: var(--status-warn);
}
.wb-security__signal-title {
  font-size: 11.5px;
  line-height: 1.45;
  color: var(--text-primary);
  word-break: break-word;
}
.wb-security__signal-detail {
  margin: 2px 0 0;
  font-size: 10.5px;
  line-height: 1.45;
  color: var(--text-tertiary);
  word-break: break-word;
}
.wb-security__actions {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 7px;
}
</style>
