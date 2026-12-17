//! Tiny bilingual message table (English / Persian).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Fa,
}

impl Lang {
    pub fn parse(s: &str) -> Lang {
        match s.trim().to_lowercase().as_str() {
            "fa" | "fa-ir" | "persian" | "farsi" => Lang::Fa,
            _ => Lang::En,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Fa => "fa",
        }
    }
    pub fn is_fa(self) -> bool {
        matches!(self, Lang::Fa)
    }
}

/// Translate a message key. Falls back to the key itself when missing.
pub fn t(lang: Lang, key: &str) -> &'static str {
    let pair: (&'static str, &'static str) = match key {
        "app.tagline" => ("AI-powered manga & manhwa translation studio", "استودیوی ترجمه‌ی مانهوا و مانگا با هوش مصنوعی"),
        "common.ok" => ("OK", "اوکی"),
        "common.warn" => ("WARN", "هشدار"),
        "common.fail" => ("FAIL", "خطا"),
        "common.info" => ("INFO", "اطلاع"),
        "common.done" => ("Done", "انجام شد"),
        "common.yes" => ("yes", "بله"),
        "common.no" => ("no", "خیر"),
        "common.not_set" => ("not set", "تنظیم نشده"),
        "config.created" => ("Created starter config", "فایل تنظیمات اولیه ساخته شد"),
        "config.exists" => ("Config already exists (use --force to overwrite)", "تنظیمات از قبل وجود دارد (برای بازنویسی --force)"),
        "config.saved" => ("Config saved", "تنظیمات ذخیره شد"),
        "config.path" => ("Config file", "فایل تنظیمات"),
        "config.invalid" => ("Config is invalid", "تنظیمات نامعتبر است"),
        "doctor.title" => ("KUMO Doctor", "دکتر کومو"),
        "doctor.config" => ("Config & folders", "تنظیمات و پوشه‌ها"),
        "doctor.fonts" => ("Bundled Persian fonts", "فونت‌های فارسی همراه"),
        "doctor.api" => ("AI API connection", "اتصال API هوش مصنوعی"),
        "doctor.ai" => ("AI diagnosis", "عیب‌یابی با هوش مصنوعی"),
        "doctor.ask_failed" => ("AI diagnosis failed", "عیب‌یابی هوش مصنوعی ناموفق بود"),
        "doctor.tools" => ("Optional tools", "ابزارهای اختیاری"),
        "doctor.writable" => ("Output folder is writable", "پوشه‌ی خروجی قابل نوشتن است"),
        "doctor.no_key" => ("No API key configured yet (run: kumo init --api-key ...)", "هنوز کلید API تنظیم نشده (اجرا کن: kumo init --api-key ...)"),
        "ai.reply" => ("AI reply", "پاسخ هوش مصنوعی"),
        "demo.title" => ("Offline demo", "دموی آفلاین"),
        "demo.output" => ("Demo output", "خروجی دمو"),
        "translate.title" => ("Translation pipeline", "پایپ‌لاین ترجمه"),
        "translate.input_missing" => ("Input not found", "ورودی پیدا نشد"),
        "translate.no_pages" => ("No pages found in input", "هیچ صفحه‌ای در ورودی پیدا نشد"),
        "translate.page" => ("Page", "صفحه"),
        "translate.annotating" => ("Reading bubbles from page image with vision AI", "خواندن حباب‌ها از تصویر صفحه با هوش مصنوعی بینایی"),
        "translate.translating" => ("Translating bubbles", "در حال ترجمه‌ی حباب‌ها"),
        "translate.rendering" => ("Rendering Persian typography", "در حال رندر تایپوگرافی فارسی"),
        "translate.packaging" => ("Packaging PDF / CBZ", "بسته‌بندی PDF / CBZ"),
        "translate.finished" => ("Finished", "تمام شد"),
        "translate.outputs" => ("Outputs", "خروجی‌ها"),
        "translate.annotation_hint" => ("No sidecar annotations found; falling back to vision AI (set a vision-capable model)", "فایل حاشیه‌نویسی پیدا نشد؛ استفاده از هوش مصنوعی بینایی (مدل بینایی را تنظیم کن)"),
        "translate.mock" => ("Mock/offline mode enabled (no API calls)", "حالت آزمایشی/آفلاین فعال است (بدون تماس با API)"),
        "translate.cached" => ("Loaded from cache", "از کش خوانده شد"),
        "ask.thinking" => ("Thinking…", "در حال فکر کردن…"),
        "ask.empty" => ("Prompt is empty", "متن پرسش خالی است"),
        "dream.title" => ("KUMO Dream — leftover tokens while you sleep", "رویای کومو — استفاده از توکن‌های باقی‌مانده وقتی خوابی"),
        "dream.scanning" => ("Mining ideas from notes, TODO files and your pin queue", "استخراج ایده‌ها از یادداشت‌ها، فایل‌های TODO و صف پین"),
        "dream.ideas_found" => ("ideas found", "ایده پیدا شد"),
        "dream.no_ideas" => ("No unfinished ideas found. Add TODOs/ideas or run: kumo pin \"your idea\"", "ایده‌ی ناتمامی پیدا نشد. TODO/ایده اضافه کن یا اجرا کن: kumo pin \"idea\""),
        "dream.picking" => ("Picking tonight's work", "انتخاب کار امشب"),
        "dream.task_start" => ("Working on task", "در حال کار روی تسک"),
        "dream.task_done" => ("Task finished", "تسک تمام شد"),
        "dream.agent_run" => ("Running external agent", "اجرای ایجنت خارجی"),
        "dream.report" => ("Morning report", "گزارش صبحگاهی"),
        "dream.dry_run" => ("Dry run: showing the plan without running", "اجرای آزمایشی: نمایش برنامه بدون اجرا"),
        "dream.finished" => ("Dream session finished", "نشست رویا تمام شد"),
        "dream.specs_only" => ("No external agent command configured; generated SPEC.md and PROMPT.md for each task (set dream.agent_command or pass --agent to let an agent build it).", "دستور ایجنت خارجی تنظیم نشده؛ برای هر تسک SPEC.md و PROMPT.md ساخته شد (برای ساخت خودکار dream.agent_command یا --agent را تنظیم کن)."),
        "dream.budget_spent" => ("Time budget reached; stopping cleanly", "بودجه‌ی زمانی تمام شد؛ توقف تمیز"),
        "ideas.title" => ("Ranked ideas", "ایده‌های رتبه‌بندی‌شده"),
        "ideas.none" => ("No ideas yet", "هنوز ایده‌ای نیست"),
        "pin.saved" => ("Pinned for the next dream", "برای رویای بعدی پین شد"),
        "report.none" => ("No dream report found yet. Run: kumo dream", "هنوز گزارش رویایی نیست. اجرا کن: kumo dream"),
        "ui.title" => ("KUMO Studio", "استودیوی کومو"),
        "ui.starting" => ("Dashboard running at", "داشبورد در حال اجرا روی"),
        "ui.stop" => ("Press Ctrl+C to stop", "برای توقف Ctrl+C را بزن"),
        "pipeline.vision_no_model" => ("Vision annotation needs a multimodal model. Set ai.vision_model to a vision-capable model or provide sidecar JSON annotations.", "حاشیه‌نویسی بینایی به مدل چندحالته نیاز دارد. ai.vision_model را روی یک مدل بینایی تنظیم کن یا فایل JSON کنار تصاویر بگذار."),
        "pipeline.api_missing" => ("AI API is not configured. Run: kumo init --api-key <key> --base-url <url> --model <model>", "API هوش مصنوعی تنظیم نشده. اجرا کن: kumo init --api-key <key> --base-url <url> --model <model>"),
        "pipeline.target_lang" => ("Target language", "زبان مقصد"),
        "pipeline.pages" => ("pages", "صفحه"),
        "pipeline.bubbles" => ("bubbles", "حباب"),
        _ => ("", ""),
    };
    match lang {
        Lang::En => pair.0,
        Lang::Fa => pair.1,
    }
}

pub fn tr(lang: Lang, key: &str) -> &str {
    let v: &'static str = t(lang, key);
    if v.is_empty() {
        key
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn messages_exist_in_both_languages() {
        for k in [
            "app.tagline",
            "doctor.title",
            "dream.title",
            "translate.finished",
            "ui.title",
        ] {
            assert!(!tr(Lang::En, k).is_empty());
            assert!(!tr(Lang::Fa, k).is_empty());
        }
        assert_eq!(Lang::parse("fa"), Lang::Fa);
        assert_eq!(Lang::parse("EN"), Lang::En);
    }
}
