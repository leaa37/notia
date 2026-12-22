//! A chat turn the router judged a large piece of work (reading many files
//! or sources, or researching, to then do something with it) becomes an AI
//! task instead of running in the turn (`tool_routing::with_task_choice`).
//! The task does not see the chat, so its goal carries the request and the
//! conversation before it; the reply tells the person where to follow it.

use super::{clipped, MAX_GOAL_CHARS, MAX_TITLE_CHARS};

/// Messages of the conversation before the request that go into the goal.
const MAX_EARLIER_MESSAGES: usize = 6;
const MAX_EARLIER_MESSAGE_CHARS: usize = 1_500;
/// Characters of the request itself; the rest of the goal is the conversation.
const MAX_REQUEST_CHARS: usize = 8_000;
const MAX_FALLBACK_TITLE_CHARS: usize = 80;

/// A message of the chat, oldest first.
pub struct TurnMessage<'a> {
    pub from_user: bool,
    pub content: &'a str,
}

/// The goal of the task: the person's last message and, for its context,
/// the conversation before it. `None` without a message of the person.
pub fn goal_from_turn(messages: &[TurnMessage<'_>]) -> Option<String> {
    let last = messages.iter().rposition(|message| message.from_user && !message.content.trim().is_empty())?;
    let mut goal = format!("Pedido de la persona:\n{}", clipped(messages[last].content, MAX_REQUEST_CHARS));
    let start = last.saturating_sub(MAX_EARLIER_MESSAGES);
    let earlier = messages[start..last]
        .iter()
        .filter(|message| !message.content.trim().is_empty())
        .map(|message| {
            let speaker = if message.from_user { "Persona" } else { "Asistente" };
            format!("{speaker}: {}", clipped(message.content, MAX_EARLIER_MESSAGE_CHARS))
        })
        .collect::<Vec<_>>();
    if !earlier.is_empty() {
        goal.push_str("\n\nConversación anterior al pedido, para entender a qué se refiere:\n");
        goal.push_str(&earlier.join("\n"));
    }
    Some(clipped(&goal, MAX_GOAL_CHARS))
}

/// The router's title or, without one, the start of the request.
pub fn title_from_turn(router_title: Option<&str>, request: &str) -> String {
    let title = router_title.map(str::trim).filter(|title| !title.is_empty()).unwrap_or_else(|| {
        request.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("Tarea del chat")
    });
    let limit = if router_title.is_some() { MAX_TITLE_CHARS } else { MAX_FALLBACK_TITLE_CHARS };
    clipped(title, limit)
}

/// The answer of the turn. `telegram`: the task was asked from Telegram,
/// where its questions and result arrive. `runs_here`: this device works it.
pub fn created_reply(title: &str, telegram: bool, runs_here: bool) -> String {
    let start = format!(
        "Es un trabajo largo, así que lo armé como Tarea IA: **{title}**. Va por pasos, una fuente por vez, y vuelca lo que encuentra a medida que avanza, así no se pierde nada si se corta."
    );
    let follow = if telegram {
        "Si necesita una confirmación o un dato te lo pregunto por acá, y cuando termine te mando el resultado. La podés seguir en Tareas IA."
    } else {
        "Seguila en Tareas IA: ahí ves cada paso y respondés si pide una confirmación o un dato."
    };
    let elsewhere = if runs_here {
        ""
    } else {
        " Este dispositivo no corre las tareas: la toma la computadora que atiende los servicios de la biblioteca en cuanto se sincronice."
    };
    format!("{start} {follow}{elsewhere}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_goal_carries_the_request_and_the_conversation_before_it() {
        let messages = [
            TurnMessage { from_user: true, content: "hola" },
            TurnMessage { from_user: false, content: "¡Hola! ¿En qué te ayudo?" },
            TurnMessage { from_user: true, content: "Revisá las últimas meet y volcalo en el task manager" },
        ];
        let goal = goal_from_turn(&messages).expect("goal");
        assert!(goal.starts_with("Pedido de la persona:\nRevisá las últimas meet y volcalo en el task manager"));
        assert!(goal.ends_with("Persona: hola\nAsistente: ¡Hola! ¿En qué te ayudo?"));
        // Only the request: no conversation section.
        assert_eq!(goal_from_turn(&messages[2..]).expect("goal"), "Pedido de la persona:\nRevisá las últimas meet y volcalo en el task manager");
        assert_eq!(goal_from_turn(&messages[1..2]), None);
        // Long conversations stay within the goal's limit.
        let long = "x".repeat(50_000);
        let many = (0..20).map(|_| TurnMessage { from_user: true, content: long.as_str() }).collect::<Vec<_>>();
        assert!(goal_from_turn(&many).expect("goal").chars().count() <= MAX_GOAL_CHARS);
    }

    #[test]
    fn the_title_is_the_routers_or_the_start_of_the_request() {
        assert_eq!(title_from_turn(Some(" Volcar reuniones "), "x"), "Volcar reuniones");
        assert_eq!(title_from_turn(None, "\nRevisá las meet\ny más"), "Revisá las meet");
        assert!(title_from_turn(None, &"a".repeat(300)).chars().count() <= MAX_FALLBACK_TITLE_CHARS);
        assert_eq!(title_from_turn(Some(""), ""), "Tarea del chat");
    }

    #[test]
    fn the_reply_says_where_to_follow_the_task() {
        assert!(created_reply("T", true, true).contains("te lo pregunto por acá"));
        assert!(created_reply("T", false, true).contains("Seguila en Tareas IA"));
        assert!(created_reply("T", false, false).contains("no corre las tareas"));
    }
}
