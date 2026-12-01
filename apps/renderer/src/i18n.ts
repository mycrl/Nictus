import i18n from "i18next";
import { initReactI18next } from "react-i18next";

export const supportedLanguages = ["zh", "en", "ja"] as const;
export type SupportedLanguage = (typeof supportedLanguages)[number];

const en = {
    "app.title": "Nictus Stream Control",
    "language.label": "Language",
    "language.zh": "中文",
    "language.en": "English",
    "language.ja": "日本語",
    "nodes.controlPlane": "NICTUS / CONTROL PLANE",
    "nodes.liveGateway": "LIVE GATEWAY",
    "nodes.systemNominal": "SYSTEM NOMINAL",
    "nodes.nodeDiscovery": "Node discovery",
    "nodes.title": "Available systems",
    "nodes.description":
        "Select an online compute node, configure the transport envelope, and establish a low-latency media session.",
    "nodes.metric.nodes": "Nodes",
    "nodes.metric.sessions": "Sessions",
    "nodes.metric.link": "Link",
    "nodes.metric.poll": "Poll",
    "nodes.metric.sync": "Sync",
    "nodes.ready": "READY",
    "nodes.pollValue": "5.0 SEC",
    "nodes.error": "ERR",
    "nodes.scanning": "Scanning node registry...",
    "nodes.registryEmpty": "Registry empty",
    "nodes.noSystems": "No systems responding",
    "nodes.noLiveNodes": "Start a Nictus node and verify that its gateway stream is attached.",
    "nodes.footerTransport": "Transport / WebRTC",
    "nodes.footerSignal": "Signal / yamux duplex stream",
    "nodes.footerBuild": "Build / NICTUS-EDGE",
    "nodes.nodeIndex": "Node {{index}}",
    "nodes.online": "Online",
    "nodes.noPreview": "No preview",
    "nodes.awaitingTelemetry": "Awaiting visual telemetry",
    "nodes.previewLive": "Preview / Live",
    "nodes.linkReady": "Link ready",
    "nodes.codec": "Codec",
    "nodes.resolution": "Resolution",
    "nodes.frameRate": "Frame rate",
    "nodes.bitrate": "Bitrate",
    "nodes.negotiating": "Negotiating link...",
    "nodes.connect": "Connect",
    "nodes.session": "Session",
    "nodes.occupied": "In use",
    "nodes.establishSession": "Establish session",
    "stream.sessionFailure": "Session failure",
    "stream.unable": "Unable to open stream",
    "stream.returnRegistry": "Return to registry",
    "stream.resolving": "Resolving session manifest...",
    "stream.unassigned": "UNASSIGNED",
    "stream.sessionLink": "Nictus session link",
    "stream.codec": "Codec",
    "stream.signal": "Signal",
    "stream.frame": "Frame",
    "stream.target": "Target",
    "stream.stable": "STABLE",
    "stream.settings": "Stream settings",
    "stream.statsDisplay": "Stats",
    "stream.statsMode.off": "Off",
    "stream.statsMode.compact": "Compact",
    "stream.statsMode.full": "Full",
    "stream.control": "Control",
    "stream.mouseMode": "Mouse",
    "stream.mouseMode.absolute": "Desktop",
    "stream.mouseMode.relative": "Game",
    "stream.audio": "Audio",
    "stream.language": "Language",
    "stream.fullscreen": "Fullscreen",
    "stream.on": "On",
    "stream.off": "Off",
    "stream.clickMedia": "Click the media surface to capture the pointer and enable audio.",
    "stream.escRelease": "ESC releases control",
    "stream.stats.latency": "Latency",
    "stream.stats.rtt": "RTT",
    "stream.stats.rate": "Rate",
    "stream.stats.video": "Video",
    "stream.stats.jitter": "Jitter",
    "stream.stats.packetLoss": "Loss",
} as const;

type TranslationResource = Record<keyof typeof en, string>;

const zh: TranslationResource = {
    "app.title": "Nictus 串流控制台",
    "language.label": "语言",
    "language.zh": "中文",
    "language.en": "English",
    "language.ja": "日本語",
    "nodes.controlPlane": "NICTUS / 控制平面",
    "nodes.liveGateway": "实时网关",
    "nodes.systemNominal": "系统正常",
    "nodes.nodeDiscovery": "节点发现",
    "nodes.title": "可用系统",
    "nodes.description": "选择在线计算节点，配置传输参数并建立低延迟媒体会话。",
    "nodes.metric.nodes": "节点",
    "nodes.metric.sessions": "会话",
    "nodes.metric.link": "链路",
    "nodes.metric.poll": "轮询",
    "nodes.metric.sync": "同步",
    "nodes.ready": "就绪",
    "nodes.pollValue": "5.0 秒",
    "nodes.error": "错误",
    "nodes.scanning": "正在扫描节点注册表...",
    "nodes.registryEmpty": "注册表为空",
    "nodes.noSystems": "没有系统响应",
    "nodes.noLiveNodes": "启动 Nictus 节点，并确认网关流已附加。",
    "nodes.footerTransport": "传输 / WebRTC",
    "nodes.footerSignal": "信令 / yamux 双向流",
    "nodes.footerBuild": "构建 / NICTUS-EDGE",
    "nodes.nodeIndex": "节点 {{index}}",
    "nodes.online": "在线",
    "nodes.noPreview": "无预览",
    "nodes.awaitingTelemetry": "等待视觉遥测",
    "nodes.previewLive": "预览 / 实时",
    "nodes.linkReady": "链路就绪",
    "nodes.codec": "编码",
    "nodes.resolution": "分辨率",
    "nodes.frameRate": "帧率",
    "nodes.bitrate": "码率",
    "nodes.negotiating": "正在协商链路...",
    "nodes.connect": "连接",
    "nodes.session": "会话",
    "nodes.occupied": "占用中",
    "nodes.establishSession": "建立会话",
    "stream.sessionFailure": "会话失败",
    "stream.unable": "无法打开串流",
    "stream.returnRegistry": "返回节点列表",
    "stream.resolving": "正在解析会话清单...",
    "stream.unassigned": "未分配",
    "stream.sessionLink": "Nictus 会话链路",
    "stream.codec": "编码",
    "stream.signal": "信令",
    "stream.frame": "画面",
    "stream.target": "目标",
    "stream.stable": "稳定",
    "stream.settings": "串流设置",
    "stream.statsDisplay": "状态",
    "stream.statsMode.off": "关闭",
    "stream.statsMode.compact": "简洁",
    "stream.statsMode.full": "完整",
    "stream.control": "控制",
    "stream.mouseMode": "鼠标",
    "stream.mouseMode.absolute": "桌面",
    "stream.mouseMode.relative": "游戏",
    "stream.audio": "音频",
    "stream.language": "语言",
    "stream.fullscreen": "全屏",
    "stream.on": "开",
    "stream.off": "关",
    "stream.clickMedia": "点击媒体画面以捕获指针并启用音频。",
    "stream.escRelease": "ESC 释放控制",
    "stream.stats.latency": "延迟",
    "stream.stats.rtt": "往返延迟",
    "stream.stats.rate": "传输速率",
    "stream.stats.video": "帧率",
    "stream.stats.jitter": "抖动",
    "stream.stats.packetLoss": "丢包",
};

const ja: TranslationResource = {
    "app.title": "Nictus ストリーム制御",
    "language.label": "言語",
    "language.zh": "中文",
    "language.en": "English",
    "language.ja": "日本語",
    "nodes.controlPlane": "NICTUS / コントロールプレーン",
    "nodes.liveGateway": "ライブゲートウェイ",
    "nodes.systemNominal": "システム正常",
    "nodes.nodeDiscovery": "ノード検出",
    "nodes.title": "利用可能なシステム",
    "nodes.description":
        "オンライン計算ノードを選択し、転送設定を構成して低遅延メディアセッションを確立します。",
    "nodes.metric.nodes": "ノード",
    "nodes.metric.sessions": "セッション",
    "nodes.metric.link": "リンク",
    "nodes.metric.poll": "ポーリング",
    "nodes.metric.sync": "同期",
    "nodes.ready": "準備完了",
    "nodes.pollValue": "5.0 秒",
    "nodes.error": "エラー",
    "nodes.scanning": "ノードレジストリを走査中...",
    "nodes.registryEmpty": "レジストリは空です",
    "nodes.noSystems": "応答するシステムがありません",
    "nodes.noLiveNodes":
        "Nictus ノードを起動し、ゲートウェイストリームが接続されていることを確認してください。",
    "nodes.footerTransport": "転送 / WebRTC",
    "nodes.footerSignal": "シグナル / yamux 双方向ストリーム",
    "nodes.footerBuild": "ビルド / NICTUS-EDGE",
    "nodes.nodeIndex": "ノード {{index}}",
    "nodes.online": "オンライン",
    "nodes.noPreview": "プレビューなし",
    "nodes.awaitingTelemetry": "映像テレメトリを待機中",
    "nodes.previewLive": "プレビュー / ライブ",
    "nodes.linkReady": "リンク準備完了",
    "nodes.codec": "コーデック",
    "nodes.resolution": "解像度",
    "nodes.frameRate": "フレームレート",
    "nodes.bitrate": "ビットレート",
    "nodes.negotiating": "リンクをネゴシエート中...",
    "nodes.connect": "接続",
    "nodes.session": "セッション",
    "nodes.occupied": "使用中",
    "nodes.establishSession": "セッションを確立",
    "stream.sessionFailure": "セッション障害",
    "stream.unable": "ストリームを開けません",
    "stream.returnRegistry": "レジストリへ戻る",
    "stream.resolving": "セッションマニフェストを解決中...",
    "stream.unassigned": "未割り当て",
    "stream.sessionLink": "Nictus セッションリンク",
    "stream.codec": "コーデック",
    "stream.signal": "シグナル",
    "stream.frame": "フレーム",
    "stream.target": "ターゲット",
    "stream.stable": "安定",
    "stream.settings": "ストリーム設定",
    "stream.statsDisplay": "状態",
    "stream.statsMode.off": "オフ",
    "stream.statsMode.compact": "簡易",
    "stream.statsMode.full": "詳細",
    "stream.control": "操作",
    "stream.mouseMode": "マウス",
    "stream.mouseMode.absolute": "デスクトップ",
    "stream.mouseMode.relative": "ゲーム",
    "stream.audio": "音声",
    "stream.language": "言語",
    "stream.fullscreen": "全画面",
    "stream.on": "オン",
    "stream.off": "オフ",
    "stream.clickMedia": "メディア画面をクリックしてポインターをキャプチャし、音声を有効にします。",
    "stream.escRelease": "ESC で制御を解除",
    "stream.stats.latency": "遅延",
    "stream.stats.rtt": "往復遅延",
    "stream.stats.rate": "転送速度",
    "stream.stats.video": "フレームレート",
    "stream.stats.jitter": "ジッター",
    "stream.stats.packetLoss": "ロス",
};

declare module "i18next" {
    interface CustomTypeOptions {
        defaultNS: "translation";
        resources: {
            translation: typeof en;
        };
    }
}

const language = detectLanguage();

void i18n
    .use(initReactI18next)
    .init({
        resources: {
            en: { translation: en },
            zh: { translation: zh },
            ja: { translation: ja },
        },
        lng: language,
        fallbackLng: "en",
        interpolation: {
            escapeValue: false,
        },
    })
    .then(() => syncDocumentLanguage(language));

i18n.on("languageChanged", (value) => {
    const language = normalizeLanguage(value);
    localStorage.setItem("nictus.language", language);
    syncDocumentLanguage(language);
});

export async function setLanguage(language: SupportedLanguage): Promise<void> {
    await i18n.changeLanguage(language);
}

function detectLanguage(): SupportedLanguage {
    const stored = localStorage.getItem("nictus.language");
    if (stored) {
        return normalizeLanguage(stored);
    }

    return normalizeLanguage(navigator.language);
}

function normalizeLanguage(language: string): SupportedLanguage {
    const languageCode = language.toLowerCase().split("-")[0];

    return supportedLanguages.includes(languageCode as SupportedLanguage)
        ? (languageCode as SupportedLanguage)
        : "en";
}

function syncDocumentLanguage(language: SupportedLanguage): void {
    document.documentElement.lang = language === "zh" ? "zh-CN" : language;
    document.title = i18n.t("app.title");
}

export default i18n;
