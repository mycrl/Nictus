import { useTranslation } from "react-i18next";

import {
    setLanguage,
    supportedLanguages,
    type SupportedLanguage,
} from "../i18n";

export function LanguageSwitcher({ compact = false }: { compact?: boolean }) {
    const { i18n, t } = useTranslation();
    const current = i18n.resolvedLanguage?.split("-")[0] as SupportedLanguage;

    return (
        <label className='inline-flex items-center border border-zinc-700 bg-black/45'>
            {!compact && (
                <span className='border-r border-zinc-800 px-2 text-[8px] font-bold tracking-[0.16em] text-zinc-600 uppercase'>
                    {t("language.label")}
                </span>
            )}
            <select
                aria-label={t("language.label")}
                className='h-7 cursor-pointer bg-transparent px-2 font-mono text-[10px] font-bold tracking-[0.1em] text-zinc-300 uppercase outline-none'
                value={current}
                onChange={(event) => {
                    void setLanguage(event.target.value as SupportedLanguage);
                }}
            >
                {supportedLanguages.map((language) => (
                    <option className='bg-zinc-950 text-zinc-200' key={language} value={language}>
                        {t(`language.${language}`)}
                    </option>
                ))}
            </select>
        </label>
    );
}
