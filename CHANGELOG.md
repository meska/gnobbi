# Changelog

## Non ancora rilasciato
- Chat aperta da una notifica (o mentre arrivano messaggi nuovi): il messaggio resta in fondo al suo posto, non più sopra messaggi più vecchi.

- Messaggi vocali: un solo pulsante di download per messaggio, con «Trascrivi» (poi «Nascondi trascrizione») accanto, dove la trascrizione è disponibile.
- Impostazioni su telefono (Android e iPhone): non compaiono più le voci che valgono solo su computer («Chiudi nella tray», la scelta «Icona» e la sezione «Sistema» vuota).
- Desktop: PagSu e PagGiù scorrono di una schermata, Inizio e Fine vanno in cima e in fondo (chat, thread, lista stanze, galleria, pannelli, impostazioni). La lista scelta è quella sotto il puntatore, altrimenti la chat; mentre si scrive un messaggio Inizio e Fine restano al testo e PagSu/PagGiù scorrono la chat.
- Messaggi vocali: l'avanzamento scorre fluido mentre suonano, anche nei thread e nella finestra separata, invece di andare a scatti.
- Un video che Gnobbi non riesce a riprodurre (per esempio un WebM) non apre più da solo un altro programma: compare «Impossibile aprire il contenuto» con «Apri con il programma di sistema». La scelta «System player» su Linux resta rispettata.
- Visualizzatore su desktop: la barra del video arriva al margine destro; lo spazio per «Salva con nome» resta solo quando i due sono sulla stessa riga.
- Video registrati col telefono: nel visualizzatore e nelle bolle hanno lo stesso orientamento del lettore di sistema, anche se capovolti o specchiati.
- Visualizzatore di foto e video: i controlli sopra l'immagine svaniscono dopo 3 secondi senza far nulla e tornano con un tocco; su desktop anche muovendo il mouse o premendo un tasto, e intanto il puntatore sopra l'immagine scompare. Restano con il video in pausa o finito, durante zoom e trascinamento, con un errore o un caricamento, con un menu aperto e con il lettore di schermo.
- Autoplay dei video: il successivo viene scaricato in anticipo anche quando sta in una pagina non ancora caricata, e i video della chat coperta dal visualizzatore non gli passano più davanti. Se lo scaricamento anticipato fallisce, il video viene richiesto di nuovo quando tocca a lui invece di essere saltato subito; su iPhone l'autoplay continua anche se il video è stato avviato dal lettore a tutto schermo del sistema.
- Scheda Video: nel visualizzatore c'è lo switch «Autoplay»; alla fine di un video parte il successivo, fino al più vecchio. Il successivo viene scaricato in anticipo; se non si carica si passa a quello dopo (dopo tre di fila ci si ferma sull'errore). Non c'è dove l'app apre i video nel lettore di sistema (Android).
- Un'immagine che non si riesce a decifrare non viene più riscaricata di continuo.
- Video dalla galleria con più account: la scelta muto o audio vale anche nelle finestre degli altri account ed è salvata subito.
- «Media, file e link»: la lista non salta più quando arrivano nuovi elementi; alla riapertura torna sull'elemento giusto, e se quello non c'è più smette di caricare la cronologia.
- Scelta di stanze, spazi e persone (inoltra, aggiungi a uno spazio, aggiungi stanza, invita): la lista usa tutta l'altezza disponibile con i pulsanti in basso, e ogni riga ha immagine o iniziali.
- «Media, file e link»: tornando da un'altra app la galleria resta com'era (scheda, elementi e posizione) invece di ricaricarsi; se il sistema ha chiuso l'app, si riapre su stanza, scheda e posizione.
- Impostazioni: «Cache dei media» con la dimensione massima (500 MB, 1, 2, 5 o 10 GB; 2 GB se non scegli), lo spazio occupato e «Svuota». Anche i video grandi (fino a 256 MB) restano sul dispositivo.
- Un video già visto non si riscarica più, nemmeno dopo aver chiuso l'app o averla lasciata in secondo piano.
- Menu «⋮» della chat e della stanza in lista: «Media, file e link» apre subito la galleria, e «‹» torna alla chat.
- Menu a comparsa più compatti.
- «Media, file e link»: il nome del mese è più piccolo e con meno spazio sopra e sotto.
- Server che risponde «troppe richieste»: Gnobbi aspetta il tempo indicato prima di ricontattarlo (gli altri server non ne risentono) e scarica al massimo 6 file alla volta da ciascun server.
- Foto e video in chat e in «Media, file e link»: non restano più riquadri vuoti. Mentre carica si vede il segnaposto, se la lettura fallisce compare «Riprova», il caricamento riprende al ritorno nell’app e le miniature liberate dalla memoria tornano quando le rivedi.
- «Media, file e link»: ogni scheda carica da sola la cronologia più vecchia finché riempie la schermata, almeno 12 elementi alla volta: il tasto «Altri risultati» non c'è più, anche quando i video (o i file, o i link) sono sporadici.
- Video aperti dalla galleria: la scelta muto o audio viene ricordata; in chat partono sempre muti.
- Le immagini AVIF si vedono in chat e a schermo intero.
- Telefono: con una foto o un video aperto a tutto schermo il display non si spegne più.
- Chat: il giorno fra i messaggi è in una pillola leggibile anche sopra lo sfondo, e scorrendo indietro la data del giorno che stai leggendo resta in alto.
- Foto e video a schermo intero su telefono: un solo colore di sfondo da bordo a bordo, anche sotto la barra di stato e l'indicatore Home (su Android fino al 14 anche le barre di sistema).
- GIF, WebP e APNG animate si muovono anche nell'anteprima grande e nell'anteprima prima dell'invio.
- Gli sticker APNG si animano in chat invece di restare fermi.
- Telefono, in verticale e in orizzontale: nel visualizzatore foto e video occupano tutto lo spazio possibile, i controlli stanno sopra e un tocco li nasconde.
- Una reazione con un testo lunghissimo ora è troncata con «…» invece di uscire dalla conversazione.
- Con la conversazione molto stretta (zoom alto e pannello info aperto) schede file, riepiloghi dei thread, messaggi eliminati, sticker e menzioni lunghissime non finiscono più tagliati.
- Zoom alto sul telefono: il nome della chat resta leggibile, «Cerca» e «Info» passano nel menu «⋮» quando non ci stanno.
- Desktop: se accanto a un pannello destro la chat diventerebbe troppo stretta, il pannello le si sovrappone e la barra di scrittura resta completa.
- Dispositivi: con zoom alto o lingue lunghe i campi delle chiavi e i loro pulsanti restano nello schermo; quando non stanno in riga il pulsante va sotto.
- Pagine e schede si chiudono allo stesso modo: «‹» su telefono, X su desktop. Su telefono «Esplora stanze» e la ricerca rapida sono pagine a tutto schermo.
- Tedesco e russo: completate le traduzioni mancanti; nomi più corti sotto le icone della barra laterale.
- Zoom alto: le righe di stato in chat e il bottone «Aggiorna» vanno a capo invece di essere tagliati.
- Elenco membri: la propria riga è allineata alle altre.
- Dialoghi: scheda su desktop, pagina intera su telefono, con «Annulla» e azione sulla stessa riga; rispondendo si vede la citazione del messaggio.
- «Riprova» sta sulla stessa riga dell'errore, i nomi delle emoji di verifica sono tradotti e i bottoni spenti restano leggibili.
- «Avanti»/Invio in «Cambia password» e nella reimpostazione passa al campo successivo invece di chiudere la tastiera.
- iPhone: dopo la compilazione automatica di utente e password, quello che scrivi va in fondo al campo.
- Linux, macOS e Windows: le immagini SVG ricevute si vedono in chat, disegnate in un processo separato; su iOS e Android restano file.
- Esc con il visualizzatore o un menu della lista chat aperto chiude solo quello: il pannello info e «Media, file e link» restano aperti.
- Finestra separata di una chat: ora rispondono i clic su foto e video, file (apri, scarica, salva), messaggi vocali, reazioni e nome di chi scrive (la sua scheda si apre nella finestra).
- Telefono: messaggi fissati, avvisi e testata della chat si vedono solo nella chat; info, «Media, file e link», membri, ricerca e thread sono pagine a sé, ognuna con il suo «indietro».
- «Media, file e link»: la scheda Media è divisa in «Foto» (con GIF e sticker) e «Video»; il visualizzatore scorre solo fra gli elementi della scheda da cui è aperto.
- «Media, file e link»: foto, video, file e link sono raggruppati per mese, con il nome del mese sopra ogni gruppo (e l'anno, se non è quello in corso).

## 0.3.1 - 2026-12-26

- Sicurezza: corrette le falle nella verifica dell'identità e nel cross-signing che un server malevolo poteva sfruttare (aggiornamento di matrix-rust-sdk a 0.20.1).
- Chat su desktop: una foto con didascalia lunga non allarga più la conversazione, e i messaggi non finiscono più tagliati a destra.
- Con la conversazione molto stretta (zoom alto e pannello info aperto) le posizioni e le bolle in entrata nei gruppi restano dentro la conversazione.
- Telefono: con il pannello di emoji, sticker e GIF aperto i messaggi non si leggono più sotto il pannello quando si scorre la chat.
- Sticker e GIF: con l'orologio selezionato si vedono tutti, con gli ultimi usati davanti.
- iPhone: i video aperti nel visualizzatore partono muti e non fermano la musica; l'icona dell'altoparlante attiva l'audio, anche a tutto schermo.
- Visualizzatore: se una foto non si apre, errore e «Riprova» stanno sulla stessa riga, centrati e con margine.
- iPhone: nel login (e in «aggiungi account» e «cambia password») torna la barra «Passwords» per compilare con le password salvate, e la scrittura nei campi continua a funzionare.
- Finestra separata di una chat: «Media, file e link» ora si apre dentro la finestra, con il visualizzatore delle immagini.
- Android: ora si incolla il testo copiato in altre app, in tutti i campi (tocco lungo → «Incolla», tasto Incolla della tastiera, Ctrl+V).
- Menu del messaggio: «Copia» su un'immagine la mette negli appunti (con didascalia: «Copia» resta il testo, «Copia immagine» l'immagine). Su Android la voce non c'è.
- Spazi nella barra laterale: quando la lista è tagliata (per esempio con la tastiera aperta) sfuma verso lo sfondo invece di finire con un taglio netto.
- Chiusura dell'app dopo un uso lungo: la lista delle stanze non accumula più dati interni che potevano farla chiudere con un errore.
- Sondaggi: i risultati aperti si aggiornano anche quando cambia solo chi ha votato cosa, a conteggi invariati.
- Sondaggi: nella pagina dei risultati lo swipe dal bordo e Esc (anche mentre carica) chiudono la pagina, senza aprire la lista delle chat.
- Chat diretta: richiederla più volte di seguito per la stessa persona non crea più stanze doppie.
- Posizione su mappa: con il mouse si ingrandisce anche con i pulsanti e con `+`/`-`, le frecce spostano la mappa, e la finestra di invio su desktop riparte dall'ultimo punto e zoom inviati se il sistema non fornisce una posizione.
- Chat: il testo che stai leggendo resta fermo quando compare «Nuovi messaggi», cambia la riga della data o arrivano messaggi più vecchi con il menu di un messaggio aperto.
- Android: con l'app chiusa la notifica mostra mittente e testo del messaggio invece di restare generica.
- Accesso: se il server non risponde o il profilo locale non è disponibile, il messaggio non chiede più di controllare le credenziali.
- Toccando un messaggio fissato (o una risposta, un risultato di ricerca) molto vecchio in una stanza grande ora si arriva al messaggio, con l'attesa visibile.
- Linux: il portachiavi di sistema bloccato viene sbloccato all'avvio (se è protetto da password compare la sua richiesta), invece di mostrare «Account non disponibile».
- GIF, WebP e APNG si animano dentro la conversazione; quelle molto grandi vengono ridotte per stare nei limiti di memoria.
- Thread: il numero di risposte arriva dal server, così i thread lunghi non risultano più sottostimati.
- Cronologia: scorrendo indietro si superano i thread lunghi senza fermarsi in anticipo su «niente di più vecchio».
- Toccando una notifica si apre il messaggio, anche da app chiusa, da un altro account o in un thread; se non si può aprire, compare un errore.
- Pacchetti sticker: se «Smetti di condividere» fallisce si può riprovare; corrette le schede Recenti e Preferiti vuote alla riapertura.
- Android: entrando nell'app la tastiera resta chiusa.
- Windows: l'aggiornamento riprova se un file è momentaneamente occupato e dice perché non è riuscito.

## 0.3.0 - 2026-12-24

- Condivisione verso Gnobbi dalle altre app su Android e iOS, con scelta di account e chat.
- Messaggi: inoltro, sticker animati, pacchetti sticker e GIF, posizione su mappa.
- Video: riproduzione nella chat su Linux e schermo intero con il lettore di sistema su iOS.
- Download automatico dei media regolabile per tipo e rete.
- Elenco degli spazi unico per tutti gli account.
- Nuovi pacchetti: Linux e Windows ARM64, APK Android, dmg macOS universale.
- Linux: l'AppImage non si chiude più all'avvio sui sistemi senza la libreria `libxkbcommon-x11`.
- Aggiunta la gestione degli account da CLI: login, logout, stato, aggiornamento e rotazione della chiave di recupero, con output JSON e codici di uscita per gli script. Vedi la [guida](ACCOUNT_CLI.md).
- Aggiunta la trascrizione dei messaggi vocali, eseguita sul dispositivo: l'audio non viene inviato a nessun servizio esterno. Il modello di riconoscimento si scarica solo dopo il tuo consenso.
- Linux: l'AppImage è costruita su Ubuntu 22.04 (glibc 2.35) e si chiama `Gnobbi-<versione>-<architettura>.AppImage`; non ci sono più varianti separate per la glibc vecchia.
