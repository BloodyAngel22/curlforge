//! Единый реестр GPUI Actions, горячих клавиш и команд палитры CurlForge.
//!
//! Одни и те же идентификаторы команд используются в горячих клавишах, кнопках,
//! палитре команд (`Ctrl+Shift+P`) и таблице сочетаний в настройках.

use std::collections::HashMap;

use gpui_kit::actions;

use crate::model::{CollectionId, CollectionMeta, RequestId, RequestMeta};

actions!(
    curlforge,
    [
        CreateVariableAction,
        CopyCurrent,
        CopyTemplateAction,
        CopyResolvedAction,
        NewRequestAction,
        NewCollectionAction,
        SaveNowAction,
        ToggleLeftPanel,
        ToggleRightPanel,
        ToggleLayoutAction,
        ApplyFind,
        SendRequestAction,
        CancelRequestAction,
        FormatCurlAction,
        OpenQuickSearch,
        OpenCommandPalette,
        OpenSettingsAction,
        ShowShortcutsAction,
        ShowResponseAction,
        ShowHistoryAction,
        RenameSelectedAction,
        CyclePaneFocusAction,
        OpenContextMenuAction,
        ImportRequestAction,
        ManageAdaptersAction,
    ]
);

/// Идентификаторы команд, доступных в палитре команд (`Ctrl+Shift+P`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    SendRequest,
    CancelRequest,
    NewRequest,
    NewCollection,
    FindRequest,
    RenameRequest,
    FormatCurl,
    CreateVariable,
    CopyTemplate,
    CopyResolved,
    SaveChanges,
    FindInActive,
    ShowResponse,
    ShowHistory,
    ToggleCollections,
    ToggleVariables,
    SwitchLayout,
    OpenSettings,
    ShowShortcuts,
    ImportRequest,
    ManageAdapters,
}

/// Описание команды для палитры и справочника горячих клавиш.
#[derive(Debug, Clone, Copy)]
pub struct CommandDescriptor {
    pub id: CommandId,
    pub label: &'static str,
    pub category: &'static str,
    pub shortcut: Option<&'static str>,
}

/// Состояние приложения, от которого зависит доступность команд.
#[derive(Debug, Clone, Copy, Default)]
pub struct CommandContext {
    pub has_active_request: bool,
    pub is_request_running: bool,
    pub is_template_mode: bool,
    pub has_selection: bool,
    pub can_copy_resolved: bool,
    pub secrets_loading: bool,
}

/// Отфильтрованная команда с признаком доступности и пояснением блокировки.
#[derive(Debug, Clone)]
pub struct CommandCandidate {
    pub descriptor: CommandDescriptor,
    pub enabled: bool,
    pub disabled_reason: Option<&'static str>,
}

/// Запись таблицы горячих клавиш в разделе Settings → Keyboard shortcuts.
#[derive(Debug, Clone, Copy)]
pub struct ShortcutEntry {
    pub keys: &'static str,
    pub action: &'static str,
    pub scope: &'static str,
}

/// Единый список команд для палитры (`Ctrl+Shift+P`).
pub const COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor {
        id: CommandId::SendRequest,
        label: "Send request",
        category: "Request",
        shortcut: Some("Ctrl+Enter"),
    },
    CommandDescriptor {
        id: CommandId::CancelRequest,
        label: "Cancel request",
        category: "Request",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::NewRequest,
        label: "New request",
        category: "Workspace",
        shortcut: Some("Ctrl+N"),
    },
    CommandDescriptor {
        id: CommandId::NewCollection,
        label: "New collection",
        category: "Workspace",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::FindRequest,
        label: "Find request",
        category: "Navigation",
        shortcut: Some("Ctrl+P"),
    },
    CommandDescriptor {
        id: CommandId::RenameRequest,
        label: "Rename request",
        category: "Request",
        shortcut: Some("F2"),
    },
    CommandDescriptor {
        id: CommandId::FormatCurl,
        label: "Format cURL",
        category: "Editor",
        shortcut: Some("Ctrl+Shift+F"),
    },
    CommandDescriptor {
        id: CommandId::CreateVariable,
        label: "Create variable from selection",
        category: "Editor",
        shortcut: Some("Ctrl+Shift+E"),
    },
    CommandDescriptor {
        id: CommandId::CopyTemplate,
        label: "Copy template",
        category: "Clipboard",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::CopyResolved,
        label: "Copy resolved cURL",
        category: "Clipboard",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::SaveChanges,
        label: "Save changes now",
        category: "Workspace",
        shortcut: Some("Ctrl+S"),
    },
    CommandDescriptor {
        id: CommandId::FindInActive,
        label: "Find in active editor",
        category: "Editor",
        shortcut: Some("Ctrl+F"),
    },
    CommandDescriptor {
        id: CommandId::ShowResponse,
        label: "Show response",
        category: "View",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::ShowHistory,
        label: "Show execution history",
        category: "View",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::ToggleCollections,
        label: "Toggle collections panel",
        category: "View",
        shortcut: Some("Ctrl+B"),
    },
    CommandDescriptor {
        id: CommandId::ToggleVariables,
        label: "Toggle variables panel",
        category: "View",
        shortcut: Some("Ctrl+Shift+B"),
    },
    CommandDescriptor {
        id: CommandId::SwitchLayout,
        label: "Switch workspace layout",
        category: "View",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::OpenSettings,
        label: "Open settings",
        category: "Preferences",
        shortcut: Some("Ctrl+,"),
    },
    CommandDescriptor {
        id: CommandId::ShowShortcuts,
        label: "Show keyboard shortcuts",
        category: "Preferences",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::ImportRequest,
        label: "Import request",
        category: "Workspace",
        shortcut: None,
    },
    CommandDescriptor {
        id: CommandId::ManageAdapters,
        label: "Manage adapters",
        category: "Workspace",
        shortcut: None,
    },
];

/// Единый справочник активных горячих клавиш для Settings.
pub const SHORTCUTS: &[ShortcutEntry] = &[
    ShortcutEntry {
        keys: "Esc",
        action: "Close top overlay, dialog, search bar, or return from detail view",
        scope: "Global",
    },
    ShortcutEntry {
        keys: "Ctrl+Enter",
        action: "Send current request",
        scope: "Workspace",
    },
    ShortcutEntry {
        keys: "Ctrl+S",
        action: "Save pending changes immediately",
        scope: "Global",
    },
    ShortcutEntry {
        keys: "Ctrl+N",
        action: "Create a new request",
        scope: "Global",
    },
    ShortcutEntry {
        keys: "Ctrl+F",
        action: "Find in the active editor or response",
        scope: "Editor / Response",
    },
    ShortcutEntry {
        keys: "Ctrl+P",
        action: "Quick search saved requests",
        scope: "Global",
    },
    ShortcutEntry {
        keys: "Ctrl+Shift+P",
        action: "Open command palette",
        scope: "Global",
    },
    ShortcutEntry {
        keys: "Ctrl+B",
        action: "Toggle collections panel",
        scope: "Global",
    },
    ShortcutEntry {
        keys: "Ctrl+Shift+B",
        action: "Toggle variables panel",
        scope: "Global",
    },
    ShortcutEntry {
        keys: "Ctrl+Shift+F",
        action: "Format cURL command (undoable)",
        scope: "Template editor",
    },
    ShortcutEntry {
        keys: "Ctrl+Shift+E",
        action: "Create variable from selection",
        scope: "Template editor",
    },
    ShortcutEntry {
        keys: "Ctrl+Shift+C",
        action: "Copy current view (Template or Resolved)",
        scope: "Workspace",
    },
    ShortcutEntry {
        keys: "Ctrl+Z",
        action: "Undo text edit",
        scope: "Editor",
    },
    ShortcutEntry {
        keys: "Ctrl+Shift+Z",
        action: "Redo text edit (also Ctrl+Y)",
        scope: "Editor",
    },
    ShortcutEntry {
        keys: "F2",
        action: "Rename active request",
        scope: "Workspace",
    },
    ShortcutEntry {
        keys: "F6",
        action: "Cycle focus between workspace panels",
        scope: "Workspace",
    },
    ShortcutEntry {
        keys: "Shift+F10",
        action: "Open contextual actions menu",
        scope: "Workspace",
    },
    ShortcutEntry {
        keys: "Ctrl+,",
        action: "Open settings",
        scope: "Global",
    },
];

/// Проверяет доступность команды в текущем контексте и возвращает причину блокировки.
pub fn command_availability(id: CommandId, ctx: CommandContext) -> (bool, Option<&'static str>) {
    match id {
        CommandId::SendRequest => {
            if !ctx.has_active_request {
                (false, Some("No active request"))
            } else if ctx.is_request_running {
                (false, Some("Request already running"))
            } else if ctx.secrets_loading {
                (false, Some("Secrets are still loading"))
            } else {
                (true, None)
            }
        }
        CommandId::CancelRequest => {
            if ctx.is_request_running {
                (true, None)
            } else {
                (false, Some("No running request"))
            }
        }
        CommandId::RenameRequest
        | CommandId::CopyTemplate
        | CommandId::ShowResponse
        | CommandId::ShowHistory => {
            if ctx.has_active_request {
                (true, None)
            } else {
                (false, Some("No active request"))
            }
        }
        CommandId::FormatCurl => {
            if !ctx.has_active_request {
                (false, Some("No active request"))
            } else if !ctx.is_template_mode {
                (false, Some("Switch to Template view"))
            } else {
                (true, None)
            }
        }
        CommandId::CreateVariable => {
            if !ctx.has_active_request {
                (false, Some("No active request"))
            } else if !ctx.is_template_mode {
                (false, Some("Switch to Template view"))
            } else if !ctx.has_selection {
                (false, Some("Select text in editor first"))
            } else {
                (true, None)
            }
        }
        CommandId::CopyResolved => {
            if !ctx.has_active_request {
                (false, Some("No active request"))
            } else if !ctx.can_copy_resolved {
                (false, Some("Fix validation issues first"))
            } else {
                (true, None)
            }
        }
        CommandId::NewRequest
        | CommandId::NewCollection
        | CommandId::FindRequest
        | CommandId::SaveChanges
        | CommandId::FindInActive
        | CommandId::ToggleCollections
        | CommandId::ToggleVariables
        | CommandId::SwitchLayout
        | CommandId::OpenSettings
        | CommandId::ShowShortcuts
        | CommandId::ImportRequest
        | CommandId::ManageAdapters => (true, None),
    }
}

/// Фильтрует команды палитры по названию или категории без учёта регистра.
pub fn filter_commands(query: &str, ctx: CommandContext) -> Vec<CommandCandidate> {
    let q = query.trim().to_lowercase();
    let mut out = Vec::new();
    for &desc in COMMANDS {
        let matches = q.is_empty()
            || desc.label.to_lowercase().contains(&q)
            || desc.category.to_lowercase().contains(&q);
        if matches {
            let (enabled, disabled_reason) = command_availability(desc.id, ctx);
            out.push(CommandCandidate {
                descriptor: desc,
                enabled,
                disabled_reason,
            });
        }
    }
    // Сначала показываем доступные команды, чтобы Enter срабатывал на полезном действии.
    out.sort_by_key(|c| !c.enabled);
    out
}

/// Элемент результата быстрого поиска запросов (`Ctrl+P`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickSearchItem {
    pub request_id: RequestId,
    pub request_name: String,
    pub collection_path: String,
}

/// Собирает и фильтрует запросы по названию и пути коллекции без учёта регистра.
/// Использует только уже загруженные в память метаданные (без тел истории и секретов).
pub fn filter_requests(
    query: &str,
    collections: &[CollectionMeta],
    requests: &[RequestMeta],
) -> Vec<QuickSearchItem> {
    let paths = build_collection_paths(collections);
    let q = query.trim().to_lowercase();

    let mut items: Vec<(u8, QuickSearchItem)> = Vec::new();
    for req in requests {
        let path = req
            .collection_id
            .as_ref()
            .and_then(|cid| paths.get(cid))
            .cloned()
            .unwrap_or_default();
        let name_lower = req.name.to_lowercase();
        let path_lower = path.to_lowercase();

        let rank = if q.is_empty() || name_lower == q {
            0
        } else if name_lower.starts_with(&q) {
            1
        } else if name_lower.contains(&q) {
            2
        } else if path_lower.contains(&q) {
            3
        } else {
            continue;
        };

        items.push((
            rank,
            QuickSearchItem {
                request_id: req.id.clone(),
                request_name: req.name.clone(),
                collection_path: path,
            },
        ));
    }

    items.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| {
                a.1.request_name
                    .to_lowercase()
                    .cmp(&b.1.request_name.to_lowercase())
            })
            .then_with(|| {
                a.1.collection_path
                    .to_lowercase()
                    .cmp(&b.1.collection_path.to_lowercase())
            })
    });

    items.into_iter().map(|(_, item)| item).collect()
}

/// Строит карту полных путей коллекций (`"Parent / Child"`) с защитой от циклов.
pub fn build_collection_paths(collections: &[CollectionMeta]) -> HashMap<CollectionId, String> {
    let by_id: HashMap<&CollectionId, &CollectionMeta> =
        collections.iter().map(|c| (&c.id, c)).collect();
    let mut out = HashMap::with_capacity(collections.len());
    for col in collections {
        let mut parts = vec![col.name.as_str()];
        let mut cur = col.parent_id.as_ref();
        let mut guard = 0usize;
        while let Some(pid) = cur {
            if guard > 32 {
                break;
            }
            guard += 1;
            if let Some(parent) = by_id.get(pid) {
                parts.push(parent.name.as_str());
                cur = parent.parent_id.as_ref();
            } else {
                break;
            }
        }
        parts.reverse();
        out.insert(col.id.clone(), parts.join(" / "));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_collections() -> (CollectionId, CollectionId, Vec<CollectionMeta>) {
        let root_id = CollectionId::new();
        let sub_id = CollectionId::new();
        let cols = vec![
            CollectionMeta {
                id: root_id.clone(),
                parent_id: None,
                name: "Payments".to_string(),
                sort_order: 0,
                is_expanded: true,
            },
            CollectionMeta {
                id: sub_id.clone(),
                parent_id: Some(root_id.clone()),
                name: "Invoices".to_string(),
                sort_order: 1,
                is_expanded: true,
            },
        ];
        (root_id, sub_id, cols)
    }

    #[test]
    fn quick_search_matches_request_name_and_collection_path_case_insensitively() {
        let (root_id, sub_id, cols) = sample_collections();
        let reqs = vec![
            RequestMeta {
                id: RequestId::new(),
                collection_id: Some(sub_id),
                name: "Get Status".to_string(),
                sort_order: 0,
                active_profile_id: None,
            },
            RequestMeta {
                id: RequestId::new(),
                collection_id: Some(root_id),
                name: "Charge Card".to_string(),
                sort_order: 1,
                active_profile_id: None,
            },
            RequestMeta {
                id: RequestId::new(),
                collection_id: None,
                name: "Healthcheck".to_string(),
                sort_order: 2,
                active_profile_id: None,
            },
        ];

        let by_path = filter_requests("invoices", &cols, &reqs);
        assert_eq!(by_path.len(), 1);
        assert_eq!(by_path[0].request_name, "Get Status");
        assert_eq!(by_path[0].collection_path, "Payments / Invoices");

        let by_name = filter_requests("STATUS", &cols, &reqs);
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].request_name, "Get Status");

        let all = filter_requests("", &cols, &reqs);
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn command_palette_filters_and_disables_unavailable_commands() {
        let empty_ctx = CommandContext::default();
        let list = filter_commands("send", empty_ctx);
        assert_eq!(list.len(), 1);
        assert!(!list[0].enabled);
        assert_eq!(list[0].disabled_reason, Some("No active request"));

        let running_ctx = CommandContext {
            has_active_request: true,
            is_request_running: true,
            is_template_mode: true,
            ..Default::default()
        };
        let cancel = filter_commands("cancel", running_ctx);
        assert_eq!(cancel.len(), 1);
        assert!(cancel[0].enabled);

        let send = filter_commands("send", running_ctx);
        assert!(!send[0].enabled);
        assert_eq!(send[0].disabled_reason, Some("Request already running"));

        let enabled_first = filter_commands("", empty_ctx);
        let first_disabled = enabled_first.iter().position(|c| !c.enabled).unwrap();
        assert!(enabled_first[first_disabled..].iter().all(|c| !c.enabled));
    }
}
