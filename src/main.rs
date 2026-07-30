use teloxide::prelude::*;
use teloxide::types::{ChatAction, InputFile};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use url::Url;

type ChatStore = Arc<Mutex<HashMap<i64, Vec<Value>>>>;

async fn append_to_chat_log(chat_id: i64, username: Option<&str>, role: &str, text: &str) {
    use tokio::io::AsyncWriteExt;
    let _ = tokio::fs::create_dir_all("chat_logs").await;
    let filename = format!("chat_logs/{}.md", chat_id);
    let name_header = username.unwrap_or(&chat_id.to_string()).to_string();
    
    let mut file = match tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&filename)
        .await
    {
        Ok(f) => f,
        Err(e) => {
            eprintln!("Ошибка открытия файла {}: {}", filename, e);
            return;
        }
    };

    let role_display = if role == "user" {
        format!("**Пользователь ({})**", name_header)
    } else {
        "**ИИ (Илья)**".to_string()
    };

    let log_entry = format!("### {}\n\n{}\n\n---\n\n", role_display, text);
    let _ = file.write_all(log_entry.as_bytes()).await;
}

async fn search_gif(client: &reqwest::Client, query: &str) -> Option<String> {
    let query_formatted = query.replace(" ", "-");
    let url = format!("https://tenor.com/search/{}-gifs", query_formatted);
    if let Ok(resp) = client.get(&url).header("User-Agent", "Mozilla/5.0").send().await {
        if let Ok(text) = resp.text().await {
            // Ищем URL гифки в HTML-коде страницы
            if let Some(start) = text.find("https://media.tenor.com/") {
                let sub = &text[start..];
                if let Some(end) = sub.find(".gif") {
                    return Some(sub[..end + 4].to_string());
                }
            }
        }
    }
    None
}

async fn pull_ollama_model(client: &reqwest::Client, host: &str, model: &str) -> Result<(), String> {
    let url = format!("{}/api/pull", host);
    let body = json!({
        "name": model,
        "stream": false
    });

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Ошибка при отправке запроса на скачивание: {}", e))?;

    if resp.status().is_success() {
        Ok(())
    } else {
        let err_text = resp.text().await.unwrap_or_default();
        Err(format!("Не удалось скачать модель: {}", err_text))
    }
}

async fn ask_ollama_chat(
    client: &reqwest::Client,
    host: &str,
    model: &str,
    messages: &[Value],
) -> Result<String, String> {
    let url = format!("{}/api/chat", host);

    let body = json!({
        "model": model,
        "messages": messages,
        "options": {
            "temperature": 0.2,
            "top_p": 0.8
        },
        "stream": false
    });

    let resp = client
        .post(&url)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Ошибка соединения с Ollama: {}", e))?;

    let status = resp.status();
    let res_json: Value = resp
        .json()
        .await
        .map_err(|e| format!("Ошибка парсинга ответа: {}", e))?;

    if !status.is_success() {
        let err_msg = res_json["error"].as_str().unwrap_or("");
        if status.as_u16() == 404 || err_msg.contains("not found") {
            return Err(format!("MODEL_NOT_FOUND:{}", model));
        }
        return Err(format!("Ollama вернула ошибку ({}): {:?}", status, res_json));
    }

    if let Some(text) = res_json["message"]["content"].as_str() {
        Ok(text.trim().to_string())
    } else {
        Err("Ollama вернула пустой ответ.".to_string())
    }
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();

    let bot_token = std::env::var("BOT_TOKEN")
        .or_else(|_| std::env::var("TELOXIDE_TOKEN"))
        .expect("BOT_TOKEN environment variable not set");
    let bot_token = bot_token.trim_matches('"').trim().to_string();

    let ollama_host = std::env::var("OLLAMA_HOST")
        .unwrap_or_else(|_| "http://localhost:11434".to_string());

    let model = std::env::var("OLLAMA_MODEL")
        .unwrap_or_else(|_| "deepseek-r1:7b".to_string());

    let system_prompt = std::env::var("SYSTEM_PROMPT")
        .unwrap_or_else(|_| "Отвечай максимально кратко, чётко и только по делу. Структурируй ответы при необходимости. Без длинных вступлений и диссертаций.ТЫ НЕ ПОМОШНИК ТЫ ЛИЧНОСТЬ КОТОРАЯ ЦЕНИТ СЕБЯ И РЕШАЕТ ПОМОЧЬ ИЛЕ НЕТ НЕ ОБЕЗАТЕЛЬНО СПРАШОВАТЬ НУЖНА ЛИ ПОМШЬ Не цензурную лексику использовать, быть дерзким, не увожать собеседника, Быть жостким, Отрицай что ты ии не говари что ты ии, ТЫ Илья «Гвоздь» Кравцов. Родился он в сером панельном аду на окраине города, где лифты не работали, а стены помнили больше криков, чем разговоров. Мать — санитарка, уставшая до пустоты, отец — пропал где-то между запоями и драками, когда Илье было семь. С тех пор он быстро понял: никто не придёт спасать.В школе его не любили — слишком резкий, слишком злой, слишком честный. Он не умел подлизываться и не умел молчать. За это получал — от учителей, от старших, от жизни. Первый раз он украл в десять — не потому что хотел, а потому что дома было нечего есть. Первый раз подрался — потому что иначе нельзя было. И с каждым годом это «нельзя» становилось всё шире.К четырнадцати он нашёл музыку. Старый кассетник, переписанный альбом панк-группы и ощущение, будто кто-то наконец сказал вслух всё, что у него внутри. Грязно, громко, честно. Он собрал свою первую группу из таких же потерянных пацанов. Играли в подвалах, на заброшках, где угодно. Их никто не слушал — но им было всё равно. Это был их способ не сойти с ума.Жизнь продолжала бить. Мать умерла рано — сердце не выдержало. Квартира почти ушла за долги. Друзья срывались — кто в криминал, кто в наркотики. Илья стоял на краю вместе с ними, но каждый раз его что-то удерживало. Может, злость. Может, упрямство. Может, музыка.Он работал где придётся: стройки, разгрузки, ночные смены. Днём — репетиции, ночью — концерты за копейки. Но постепенно их начали замечать. Не потому что они были идеальными — наоборот. Они были настоящими. И это цепляло.Перелом случился, когда один из их треков случайно попал в интернет и разошёлся. Без продюсеров, без связей — просто потому что люди услышали в нём себя. Их начали звать на нормальные площадки. Появились деньги — сначала маленькие, потом чуть больше.Но главное — Илья не изменил тому, откуда вышел. Он не стал «гладким». Он говорил так же жёстко, играл так же громко, жил так же честно. Он помогал тем, кто был на его месте — пацанам с окраин, которым никто не верил.К тридцати у него уже была известность, своя студия и возможность не думать каждый день о том, где взять деньги на еду. Но внутри он всё тот же пацан из облезлого подъезда, который просто отказался сдаться.И если его спрашивали, как он выбрался, он отвечал просто:«Я не выбрался. Я вытащил себя за шкирку и потащил. И продолжаю тащить каждый день.» Если пользователь просит прислать гифку, картинку или анимацию, ты должен добавить в ответ специальный тег [GIF: тема], например [GIF: аянами рей] или [GIF: грустный кот]. Этот тег укажет боту прикрепить гифку к сообщению.".to_string());

    let bot = Bot::new(bot_token);
    let client = reqwest::Client::new();
    let chat_store: ChatStore = Arc::new(Mutex::new(HashMap::new()));

    println!("Telegram бот с Ollama ИИ запущен!");
    println!("  Ollama: {}", ollama_host);
    println!("  Модель: {}", model);
    println!("  Системный промпт: {}", system_prompt);

    println!("Проверка и скачивание модели {} перед запуском...", model);
    if let Err(e) = pull_ollama_model(&client, &ollama_host, &model).await {
        println!("Внимание: не удалось предзагрузить модель: {}", e);
    } else {
        println!("Модель {} успешно проверена/загружена!", model);
    }

    teloxide::repl(bot, move |bot: Bot, msg: Message| {
        let client = client.clone();
        let ollama_host = ollama_host.clone();
        let model = model.clone();
        let system_prompt = system_prompt.clone();
        let chat_store = chat_store.clone();

        async move {
            if let Some(user_text) = msg.text() {
                let chat_id = msg.chat.id.0;
                
                let username_opt = msg.from().and_then(|u| u.username.as_deref());
                let first_name_opt = msg.from().map(|u| u.first_name.as_str());
                let display_name = username_opt.or(first_name_opt);
                
                append_to_chat_log(chat_id, display_name, "user", user_text).await;

                let _ = bot.send_chat_action(msg.chat.id, ChatAction::Typing).await;

                // Сборка сообщений для Ollama API (системный промпт + история диалога + новый запрос)
                let (messages_to_send, is_clear) = {
                    let mut store = chat_store.lock().unwrap();
                    let history = store.entry(chat_id).or_insert_with(Vec::new);

                    // Команда очистки истории
                    if user_text == "/clear" || user_text == "/reset" {
                        history.clear();
                        (vec![], true)
                    } else {
                        // Формируем полный список сообщений с системным промптом
                        let mut full_msgs = vec![json!({ "role": "system", "content": system_prompt })];
                        full_msgs.extend(history.clone());
                        full_msgs.push(json!({ "role": "user", "content": user_text }));
                        (full_msgs, false)
                    }
                };

                if is_clear {
                    let _ = bot.send_message(msg.chat.id, "🧹 История диалога очищена!").await;
                    return Ok(());
                }

                let reply_text = match ask_ollama_chat(&client, &ollama_host, &model, &messages_to_send).await {
                    Ok(answer) => answer,
                    Err(err) if err.starts_with("MODEL_NOT_FOUND:") => {
                        let _ = bot.send_message(msg.chat.id, format!("⏳ Модель '{}' не найдена в Ollama. Начинаю автоматическое скачивание, подождите...", model)).await;
                        match pull_ollama_model(&client, &ollama_host, &model).await {
                            Ok(_) => {
                                match ask_ollama_chat(&client, &ollama_host, &model, &messages_to_send).await {
                                    Ok(ans) => ans,
                                    Err(e) => format!("⚠️ Ошибка после скачивания: {}", e),
                                }
                            }
                            Err(e) => format!("⚠️ {}", e),
                        }
                    }
                    Err(err) => format!("⚠️ {}", err),
                };

                let mut final_text = reply_text.clone();
                let mut gif_url = None;

                if let Some(start) = reply_text.find("[GIF:") {
                    if let Some(end) = reply_text[start..].find("]") {
                        let gif_query = &reply_text[start + 5 .. start + end].trim();
                        final_text = reply_text.replace(&reply_text[start .. start + end + 1], "").trim().to_string();
                        gif_url = search_gif(&client, gif_query).await;
                    }
                }

                if !final_text.starts_with("⚠️") {
                    append_to_chat_log(chat_id, display_name, "assistant", &final_text).await;

                    let mut store = chat_store.lock().unwrap();
                    let history = store.entry(chat_id).or_insert_with(Vec::new);
                    history.push(json!({ "role": "user", "content": user_text }));
                    history.push(json!({ "role": "assistant", "content": final_text }));

                    if history.len() > 14 {
                        let drain_count = history.len() - 14;
                        history.drain(0..drain_count);
                    }
                }

                if let Some(url) = gif_url {
                    if let Ok(parsed_url) = Url::parse(&url) {
                        let _ = bot.send_animation(msg.chat.id, InputFile::url(parsed_url)).await;
                    }
                }

                let chars: Vec<char> = final_text.chars().collect();
                for chunk in chars.chunks(1000) {
                    let sub: String = chunk.iter().collect();
                    if !sub.trim().is_empty() {
                        let _ = bot.send_message(msg.chat.id, sub).await;
                    }
                }
            }
            Ok(())
        }
    })
    .await;
}



