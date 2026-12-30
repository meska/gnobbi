// Share sheet suggestions, for the two extensions (the app donates from Rust: src/bin/gnobbi/suggestions.rs). The rule of what may
// be suggested lives in the Rust core (crates/gnobbi-nse, suggest.rs). Names and pictures only, never message content.
import Foundation
import Intents
import os

/// `conversation` is also the interaction's group: the app deletes the donations of a chat by it.
/// `image`: the chat's picture, on the parameter the system reads it from for a named conversation.
func donate(_ intent: INSendMessageIntent, conversation: String, direction: INInteractionDirection, image: Data?, log: Logger) {
    if let image, !image.isEmpty, intent.speakableGroupName != nil {
        intent.setImage(INImage(imageData: image), forParameterNamed: \.speakableGroupName)
    }
    let interaction = INInteraction(intent: intent, response: nil)
    interaction.direction = direction
    interaction.groupIdentifier = conversation
    interaction.donate { error in // best effort; nothing waits for it
        if let error { log.error("share suggestion not donated: \((error as NSError).code, privacy: .public)") }
    }
}
