//! "What's new": the changes of every version in plain words, built into the program (no internet
//! needed), in Russian and English. The newest version comes first.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tag {
    New = 0,
    Better = 1,
    Fixed = 2,
}

pub struct Item {
    pub tag: Tag,
    pub ru: &'static str,
    pub en: &'static str,
    /// where "Попробовать" leads: "chat", "history", "set:<a setting>"; "" — no button
    pub go: &'static str,
}

pub struct Version {
    pub version: &'static str,
    /// (day, month)
    pub date: (u32, u32),
    pub items: &'static [Item],
}

const fn n(ru: &'static str, en: &'static str) -> Item {
    Item { tag: Tag::New, ru, en, go: "" }
}
/// New, with a "Попробовать" button.
const fn t(ru: &'static str, en: &'static str, go: &'static str) -> Item {
    Item { tag: Tag::New, ru, en, go }
}
const fn b(ru: &'static str, en: &'static str) -> Item {
    Item { tag: Tag::Better, ru, en, go: "" }
}
const fn f(ru: &'static str, en: &'static str) -> Item {
    Item { tag: Tag::Fixed, ru, en, go: "" }
}

pub const VERSIONS: &[Version] = &[
    Version {
        version: "1.7.0",
        date: (29, 12),
        items: &[
            n("Окно стало маленьким: сначала только поле. Разговор появляется над ним, поле всегда внизу.", "The window is small now: only the field at first. The talk appears over it, the field is always at the bottom."),
            n("Ответ сразу целиком: сверху самое главное, под чертой подробности. Кнопки «Подробнее» больше нет.", "The whole answer at once: the main thing on top, the details under a line. There is no More button any longer."),
            n("Картинки в ответе: спросите, как выглядит животное, место или вещь.", "Pictures in the answer: ask what an animal, a place or a thing looks like."),
            n("Снимок экрана виден над вопросом, с которым вы его отправили.", "A screenshot is shown over the question it was sent with."),
            n("«Закрой все вкладки, кроме первой»: или кроме последней, ютуба, любой по названию. Сначала спрашивает.", "“Close all the tabs but the first”: or but the last one, YouTube, any by its name. It asks first."),
            b("Помощник не мешает: вместо карточек на каждое действие меняется значок у часов. Видны только ответы, вопросы и ошибки.", "The helper stays out of the way: the icon by the clock changes instead of a card for every action. Only answers, questions and problems are shown."),
            b("Решение теста останавливают и «перестань решать», «всё, хватит», «не решай больше». «Подожди» ставит на паузу.", "A test being solved also stops at “stop solving” in your own words; “wait” pauses it."),
            b("Понимает кнопки румынских тестов и перед сдачей спрашивает.", "Understands the buttons of Romanian tests and asks before handing one in."),
            b("Claude начинает отвечать примерно вдвое быстрее, если окно уже открыто.", "Claude starts answering about twice as fast when the window is already open."),
            f("Gemini с бесплатным ключом на каждый вопрос отвечал «Лимит Gemini».", "Gemini with a free key answered every question with “limit reached”."),
            f("Groq перестал искать в интернете.", "Groq no longer looked things up on the web."),
            f("Помощник откликался на шмыганье и шум вместо своего имени.", "The helper took sniffing and noise for its name."),
            f("«Не слушай меня» не выключало прослушку.", "“Stop listening to me” did not switch the listening off."),
            f("«Перестань решать тест» закрывало вкладку с тестом.", "“Stop solving the test” closed the tab with the test."),
            f("В тесте «Отправить вкладку» браузера принималось за сдачу, а в длинной форме портился уже отмеченный ответ.", "In a test the browser's own “Send tab” was taken for handing it in, and in a long form an answer already given could be spoiled."),
            f("Поставленный лайк тут же снимался.", "A like was taken back right after it was given."),
            f("Длинные слова, ссылки и таблицы вылезали за край ответа.", "Long words, links and tables stuck out of the answer."),
        ],
    },
    Version {
        version: "1.6.1",
        date: (22, 12),
        items: &[
            n("Напоминания по часам: «напомни в восемь вечера». Не пропадают после перезапуска, отменяются словами.", "Reminders by the clock: “remind me at eight in the evening”. They survive a restart and can be cancelled by voice."),
            n("Новые команды: «закрой остальные вкладки», «найди похожую песню по …», «поставь курсор на центр».", "New commands: “close the other tabs”, “find a song like …”, “put the pointer in the middle”."),
            b("YouTube и SoundCloud открываются в уже открытой вкладке, а не каждый раз в новой.", "YouTube and SoundCloud open in the tab they are already in, not in a new one every time."),
            b("Помощник проверяет себя по экрану: «готово» говорит, только когда видит, что получилось. Не вышло — пробует иначе или говорит почему.", "The helper checks itself on the screen: it says done only when it sees that it worked. If not, it tries another way or tells you why."),
            b("Своё имя лучше слышит поверх музыки и видео. А «сделай тише», «поставь на паузу» и «следующая песня» понимает при музыке и без имени.", "It hears its name better over music and videos. And “turn it down”, “pause it” and “next song” work over music without the name."),
            b("Частые просьбы выполняет сразу, даже сказанные по-своему: «чуть потише», «включи второй», «ладно, закрой браузер».", "Everyday requests are done at once, even in your own words: “a bit quieter”, “play the second one”, “all right, close the browser”."),
            b("Пишет текст в поля Claude, ChatGPT и страниц в Edge и Firefox.", "Types into the fields of Claude, ChatGPT and web pages in Edge and Firefox."),
            b("Прежде чем стереть весь текст, удалить или отправить, спрашивает.", "Asks before erasing all the text, deleting or sending."),
            f("«Похожая песня» на SoundCloud уводила на YouTube или включала ту же самую песню.", "A similar song asked for on SoundCloud opened on YouTube or was the very same song."),
            f("На SoundCloud включалась песня, закрытая для вашей страны, и ничего не играло.", "SoundCloud opened a song closed for your country, and nothing played."),
            f("«Включи второй» могло искать ролик без конца, если сверху на странице реклама.", "“Play the second one” could search for the video endlessly when the page began with an advertisement."),
            f("«Сделай саундклауд на весь экран» увеличивало ответ помощника, а не сайт.", "“SoundCloud over the whole screen” made the helper's answer bigger instead of the site."),
            f("«Листай ниже» иногда говорило «готово», а страница стояла на месте.", "“Scroll down” sometimes said done while the page did not move."),
            f("Посторонний звук отменял вопрос «да или нет», а «окей» из видео считалось согласием.", "A sound in the room cancelled the “yes or no” question, and an “okay” from a video counted as a yes."),
            f("«Открой браузер» открывал ещё одно окно, если браузер был свёрнут.", "“Open the browser” opened one more window when the browser was minimized."),
            f("Окно замирало, пока помощник открывал программу или ждал плеер.", "The window froze while the helper was opening a program or waiting for a player."),
        ],
    },
    Version {
        version: "1.6.0",
        date: (18, 12),
        items: &[
            n("Новый вид окна: разговор сообщениями, как в мессенджере. Сначала сам ответ, остальное — под «Подробнее».", "A new look of the window: the talk is shown as messages, like in a messenger. The answer itself first, the rest under More."),
            t("Голосовой помощник: держи правый Shift и скажи «открой ютуб», «сделай тише», «найди погоду» — он сделает. Сначала выключен, включается в настройках.", "A voice helper: hold the right Shift and say what to do: open a site, turn the sound down, find the weather. Off at first; switch it on in the settings.", "set:helper"),
            t("Распознавание речи прямо на компьютере: быстрее и без интернета. По желанию, скачивается из настроек помощника.", "Speech recognition right on your computer: faster and without the internet. Optional, downloaded from the helper's settings.", "set:helper"),
            t("Маскот: паук, огонёк, ёжик, робот, летучая мышь, совёнок или кот. Сидит в чате и слушает у курсора, когда говоришь.", "A mascot: a spider, a wisp, a hedgehog, a robot, a bat, an owlet or a cat. It sits in the chat and listens by the pointer while you speak.", "set:mascot"),
            t("«Поверх окон» почти незаметно: только текст ответа, без фона и рамки, мышь проходит насквозь. Исчезает сам через 20 секунд.", "Over windows is barely noticeable now: only the words of the answer, no background or frame, the mouse goes through. It leaves by itself after 20 seconds.", "set:overlay"),
            t("История: слева список с поиском, справа весь ответ. Любой разговор можно продолжить.", "The history: a list with a search on the left, the whole answer on the right. Any chat can be continued.", "history"),
            n("Пустое окно предлагает продолжить три последних разговора.", "The empty window offers to continue the last three chats."),
            n("Ответ с проверкой в интернете и ссылками на источники: значок лупы в поле ввода.", "An answer checked on the web, with links to the sources: the magnifier in the input field."),
            b("Настройки по разделам, как в Windows. Не знаешь, где что, — напиши своими словами в строке «Спроси меня».", "The settings are in sections, like in Windows. Not sure where something is? Type it in your own words in the Ask me line."),
            b("Нейросеть выбирается прямо в шапке окна.", "The AI is chosen right in the header of the window."),
            b("Палец вниз под ответом — сразу другой вариант.", "Thumbs down under an answer gives another one at once."),
            b("Esc закрывает по одному: запись, ответ поверх окон, настройки, окно.", "Esc closes one thing at a time: the recording, the answer over windows, the settings, the window."),
        ],
    },
    Version {
        version: "1.5.2",
        date: (6, 12),
        items: &[
            n("Кнопка «Новый чат» в верхней полосе окна (и Ctrl+N): начать разговор с чистого листа. Прошлый диалог остаётся в истории.", "A New chat button in the top bar of the window (and Ctrl+N): start the conversation from scratch. The previous dialog stays in the history."),
            n("Нейросеть ChatGPT — через приложение Codex, по вашему аккаунту ChatGPT. Ключ не нужен, модели Luna, Sol и Astra.", "ChatGPT as an AI, through the Codex app with your ChatGPT account. No key needed; models Luna, Sol and Astra."),
            n("Нейросеть Gemini 4 — через Antigravity CLI, по вашему аккаунту Google. Ключ не нужен, подходит и бесплатный аккаунт (лимит на неделю).", "Gemini 4 as an AI, through the Antigravity CLI with your Google account. No key needed; a free account works too (weekly limit)."),
            n("Нейросеть Claude — через Claude Code, по вашей подписке. Модели Haiku, Sonnet и Opus.", "Claude as an AI, through Claude Code with your subscription. Models Haiku, Sonnet and Opus."),
            n("Карточки ChatGPT, Gemini 4 и Claude сами проверяют, всё ли готово, и подсказывают, чего не хватает: установить программу, войти в аккаунт или подождать лимит.", "The ChatGPT, Gemini 4 and Claude cards check that everything is ready and tell you what is missing: install the program, sign in, or wait for the limit."),
            b("Если выбранная нейросеть не ответила, вопрос уходит и в ChatGPT, Gemini 4 или Claude — когда их программы установлены.", "If the chosen AI did not answer, the question can also go to ChatGPT, Gemini 4 or Claude when their programs are installed."),
        ],
    },
    Version {
        version: "1.5.0",
        date: (3, 12),
        items: &[
            n("Режимы «Повседневный», «Для тестов» и «Свой» — переключаются в один клик в верхней полосе окна. «Для тестов»: ответ в маленьком окне поверх всего, прозрачность 40 %, ответы короткие. «Свой» запоминает ваш вид.", "Everyday, For tests and Own modes, switched in one click in the top bar of the window. For tests: the answer in a small window on top of everything, opacity 40 %, short answers. Own keeps your look."),
            n("Alt+W без выделения: экран слегка затемняется — обведите мышью нужное (углы можно тянуть) и выберите «Спросить», «Перевести» или «Копировать текст». Клик без выделения — весь экран.", "Alt+W with nothing selected: the screen dims slightly. Circle what you need with the mouse (the corners can be dragged) and choose Ask, Translate or Copy text. A click without a selection takes the whole screen."),
            n("«Копировать текст» достаёт текст с картинки прямо на компьютере, без интернета.", "Copy text reads the text from the picture right on your computer, without the internet."),
            n("«Всё окно» — вопрос по всему окну, даже по тому, что не видно на экране: длинная страница в браузере или документ. Пустой Enter — коротко перескажу.", "Whole window: ask about the entire window, even the part that is off the screen, such as a long web page or a document. An empty Enter gives a short summary."),
            n("Под ответом — подсказки, что спросить дальше: нажмите, и вопрос задан.", "Under the answer there are suggestions of what to ask next: click one and the question is asked."),
            b("Сам ответ — первой строкой и выделен цветом, подробности — ниже.", "The answer itself comes first and is highlighted; details follow."),
            b("Проще: под ответом только «Перевести» и «Копировать», в пустом окне — одна подсказка, в простых настройках — нейросеть, клавиши, тема и размер текста. Остальное — в «Расширенных».", "Simpler: under the answer only Translate and Copy, one hint in the empty window, and the simple settings keep only the AI, keys, theme and text size. Everything else is in Advanced."),
            b("Настройки «Как отвечать» больше нет: ответ сам становится коротким или подробным по вопросу.", "The answer style setting is gone: the answer is short or detailed depending on the question."),
        ],
    },
    Version {
        version: "1.4.1",
        date: (29, 11),
        items: &[
            n("«Своя нейросеть»: вставьте ключ любой нейросети (OpenAI, Claude, OpenRouter, DeepSeek…) — программа сама узнает сервис и покажет его модели.", "Own AI: paste a key of any AI (OpenAI, Claude, OpenRouter, DeepSeek…), and the app recognizes the service and shows its models."),
            n("Настройка «Запасная нейросеть»: если выбранная не ответила, вопрос сразу уходит в другую, к которой есть ключ. Её можно выключить.", "The Spare AI setting: if the chosen AI did not answer, the question goes straight to another one that has a key. It can be switched off."),
            b("Запасная нейросеть выручает не только при лимите, но и когда сервис перегружен, долго молчит или выдаёт ошибку — в том числе если основная Gemini.", "The spare AI helps not only at the limit but also when a service is overloaded, silent for too long or gives an error, including when Gemini is the main one."),
        ],
    },
    Version {
        version: "1.4.0",
        date: (20, 11),
        items: &[
            n("Одна клавиша на всё: Alt+W сам понимает, спросить про выделенный текст или сделать снимок экрана, и ответ приходит сразу.", "One key for everything: Alt+W figures out whether to ask about the selected text or take a screenshot, and the answer comes at once."),
            n("Голосовой ввод: зажми F8, скажи вопрос и отпусти.", "Voice input: hold F8, say your question and let go."),
            n("Кнопки под ответом: «Объясни», «Короче», «Переведи», «Другой вариант».", "Buttons under the answer: Explain, Shorter, Translate, Another answer."),
            n("Когда у Groq кончается лимит, на этот вопрос отвечает Gemini.", "When Groq runs out of its limit, Gemini answers that question."),
            b("Новый спокойный вид: компактное окно, вопрос и ответ как в мессенджере, простые настройки и «Расширенные».", "A new calm look: a compact window, question and answer like in a messenger, simple settings plus Advanced."),
            b("Тема и язык сами берутся из Windows.", "The theme and language follow Windows."),
            b("Ответ всегда приходит целиком: кнопки «Подробнее» больше нет, объяснение — по кнопке «Объясни».", "The answer always comes in full: the More button is gone, use Explain instead."),
            f("Окно иногда открывалось большим, размером для настроек.", "The window sometimes opened as large as the settings."),
            f("Подробный ответ на большое задание иногда не приходил: «Groq вернул пустой ответ».", "A detailed answer to a big task sometimes did not come: \"Groq returned an empty answer\"."),
            f("После Alt+Q пропадали скопированные файлы и оформление текста в буфере обмена.", "After Alt+Q, copied files and text formatting disappeared from the clipboard."),
        ],
    },
    Version {
        version: "1.3.3",
        date: (18, 11),
        items: &[
            b("Поле запроса переносит строки и растёт, пока вы печатаете. Enter отправляет, Shift+Enter — новая строка.", "The question field wraps and grows while you type. Enter sends, Shift+Enter starts a new line."),
            f("Длинный запрос и длинный ключ API уходили за край поля.", "A long question or API key ran past the edge of the field."),
            f("Длинный ответ иногда не листался до конца.", "A long answer sometimes could not be scrolled to the end."),
        ],
    },
    Version {
        version: "1.3.1",
        date: (3, 11),
        items: &[
            n("Аккуратные ответы: заголовки, списки, блоки кода и формулы.", "Tidy answers: headings, lists, code blocks and formulas."),
            n("Скрепка: к вопросу можно прикрепить текстовые файлы.", "Paperclip: attach text files to a question."),
            n("Английский язык интерфейса и ответов.", "English interface and answers."),
            n("Режим «Поверх окон» для игр, видео и лекций.", "The On top mode for games, videos and lectures."),
            b("Язык ответа по умолчанию — русский, если вопрос не на другом языке.", "Answers are in Russian by default unless the question is in another language."),
            f("Groq иногда отвечал ошибкой «Request too large».", "Groq sometimes replied with a Request too large error."),
        ],
    },
    Version {
        version: "1.3.0",
        date: (1, 11),
        items: &[
            n("Свой выбор области для скриншота: экран замирает, обведите нужное мышью.", "Own area picker for screenshots: the screen freezes, drag around what you need."),
            n("Свой акцентный цвет и настройка значка в трее.", "Your own accent colour and a tray icon setting."),
            b("В простое программа почти не занимает память.", "When idle the program uses almost no memory."),
            b("Плавные анимации окна, панелей и кнопок.", "Smooth animations of the window, panels and buttons."),
            f("Окно со скриншотом появлялось только после лишнего клика.", "The screenshot window appeared only after an extra click."),
        ],
    },
    Version {
        version: "1.2.0",
        date: (31, 10),
        items: &[
            n("Обновления приходят сами: полоса «Обновить» над ответом.", "Updates arrive by themselves: the Update strip above the answer."),
            n("Кнопка «Стоп», подсказки у кнопок, миниатюры скриншотов.", "A Stop button, tooltips, screenshot thumbnails."),
            n("Свой промпт и заготовки стиля ответов.", "Own prompt and answer style presets."),
        ],
    },
    Version {
        version: "1.1.0",
        date: (31, 10),
        items: &[n("Скриншот всего экрана без «Ножниц».", "A whole-screen screenshot without the Snipping Tool.")],
    },
    Version {
        version: "1.0.0",
        date: (31, 10),
        items: &[n("Первая версия: вопросы по выделенному тексту, скриншоту и в чате.", "The first version: questions about selected text, screenshots and in the chat.")],
    },
];

const MONTHS_RU: [&str; 12] = ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];
const MONTHS_EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// "20 ноября" / "November 20"
pub fn date_text(v: &Version) -> String {
    let (d, m) = v.date;
    let i = (m.clamp(1, 12) - 1) as usize;
    if crate::i18n::is_en() { format!("{} {d}", MONTHS_EN[i]) } else { format!("{d} {}", MONTHS_RU[i]) }
}

pub fn item_text(it: &Item) -> &'static str {
    if crate::i18n::is_en() { it.en } else { it.ru }
}

#[cfg(test)]
mod tests {
    #[test]
    fn current_version_is_described() {
        assert_eq!(super::VERSIONS[0].version, env!("CARGO_PKG_VERSION"), "add the new version to changelog.rs");
        for v in super::VERSIONS {
            assert!(!v.items.is_empty());
        }
    }
}
