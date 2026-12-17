package com.evohime.android;

import android.Manifest;
import android.animation.ValueAnimator;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RadialGradient;
import android.graphics.Shader;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.media.AudioAttributes;
import android.os.Handler;
import android.os.Looper;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;
import android.widget.ScrollView;
import android.widget.Switch;
import android.service.voice.VoiceInteractionSession;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.view.Gravity;
import android.view.View;
import android.view.Window;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.ArrayList;
import java.util.Locale;

/** Transient, frosted assistant sheet. All model requests still go through Core. */
final class EvaAssistantSession extends VoiceInteractionSession implements RecognitionListener {
    private static final int CYAN = Color.rgb(80, 218, 255);
    private static final int VIOLET = Color.rgb(173, 130, 255);
    private final Context context;
    private SpeechRecognizer recognizer;
    private final AssistantCallbackEpoch recognitionEpoch = new AssistantCallbackEpoch();
    private Runnable recognitionWatchdog;
    private TextView status;
    private VoiceOrb orb;
    private Button listenButton;
    private View card;
    private boolean listening;
    private boolean visible;
    private TextView transcript, answer, modelLabel;
    private ScrollView answerScroll;
    private Button retryButton, discardButton, replayButton, openButton, stopSpeechButton;
    private Switch conversationMode, speechMode;
    private final Runnable followUp = this::beginListening;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable observer = this::renderTurn;
    private String seenAnswer = "";
    private TextToSpeech tts;
    private int speechGeneration, engineGeneration;
    private boolean speaking, ttsReady;
    private String pendingSpeech = "";
    private Runnable speechWatchdog;

    EvaAssistantSession(Context context) {
        super(context);
        this.context = context;
    }

    private int dp(float value) {
        return Math.round(context.getResources().getDisplayMetrics().density * value);
    }

    private GradientDrawable glass(int radius, int stroke, int from, int to) {
        GradientDrawable shape = new GradientDrawable(
            GradientDrawable.Orientation.TL_BR, new int[]{from, to});
        shape.setCornerRadius(dp(radius));
        shape.setStroke(dp(1), stroke);
        return shape;
    }

    @Override public void onCreate() {
        super.onCreate();
        Window window = getWindow().getWindow();
        if (window != null) {
            window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            window.setDimAmount(0.18f);
            window.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
            window.setGravity(Gravity.BOTTOM);
            window.setLayout(WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.WRAP_CONTENT);
            window.setNavigationBarColor(Color.TRANSPARENT);
        }
    }

    @Override public View onCreateContentView() {
        FrameLayout root = new FrameLayout(context);
        root.setBackgroundColor(Color.TRANSPARENT);
        root.setPadding(dp(12), dp(10), dp(12), dp(16));

        LinearLayout sheet = new LinearLayout(context);
        sheet.setOrientation(LinearLayout.VERTICAL);
        sheet.setGravity(Gravity.CENTER_HORIZONTAL);
        sheet.setPadding(dp(22), dp(12), dp(22), dp(18));
        sheet.setBackground(glass(32, 0x7796dafa, 0xde182d48, 0xe91c1c38));
        sheet.setElevation(dp(18));
        sheet.setClipToPadding(false);
        card = sheet;
        ScrollView panelScroll = new ScrollView(context);
        panelScroll.setFillViewport(false);
        panelScroll.setVerticalScrollBarEnabled(false);
        panelScroll.addView(sheet, new ScrollView.LayoutParams(-1, -2));
        root.addView(panelScroll, new FrameLayout.LayoutParams(-1, -2));

        View handle = new View(context);
        handle.setBackground(glass(10, Color.TRANSPARENT, 0x88afc6db, 0x66afc6db));
        LinearLayout.LayoutParams handleParams = new LinearLayout.LayoutParams(dp(42), dp(4));
        handleParams.bottomMargin = dp(15);
        sheet.addView(handle, handleParams);

        TextView title = new TextView(context);
        title.setText("Ева");
        title.setGravity(Gravity.CENTER);
        title.setTextColor(Color.WHITE);
        title.setTextSize(22);
        title.setTypeface(android.graphics.Typeface.DEFAULT, android.graphics.Typeface.BOLD);
        sheet.addView(title);

        TextView subtitle = new TextView(context);
        subtitle.setText("Голосовой помощник");
        subtitle.setGravity(Gravity.CENTER);
        subtitle.setTextColor(0xffb7c8e7);
        subtitle.setTextSize(13);
        LinearLayout.LayoutParams subParams = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        subParams.topMargin = dp(3);
        sheet.addView(subtitle, subParams);
        modelLabel = new TextView(context);
        modelLabel.setGravity(Gravity.CENTER);
        modelLabel.setTextColor(0xff9aabc5);
        modelLabel.setTextSize(12);
        modelLabel.setMaxLines(2);
        modelLabel.setEllipsize(android.text.TextUtils.TruncateAt.END);
        sheet.addView(modelLabel, new LinearLayout.LayoutParams(-1, -2));

        orb = new VoiceOrb(context);
        LinearLayout.LayoutParams orbParams = new LinearLayout.LayoutParams(dp(196), dp(176));
        orbParams.topMargin = dp(5);
        sheet.addView(orb, orbParams);
        orb.setOnClickListener(v -> beginListening());
        orb.setContentDescription("Начать распознавание речи");

        status = new TextView(context);
        status.setText("Готова слушать");
        status.setTextColor(0xffd5e7ff);
        status.setTextSize(15);
        status.setGravity(Gravity.CENTER);
        status.setMaxLines(3);
        LinearLayout.LayoutParams statusParams = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        statusParams.topMargin = dp(1);
        statusParams.bottomMargin = dp(18);
        sheet.addView(status, statusParams);

        transcript = new TextView(context);
        transcript.setTextColor(0xffb7c8e7);
        transcript.setTextSize(13);
        transcript.setMaxLines(3);
        transcript.setVisibility(View.GONE);
        sheet.addView(transcript, new LinearLayout.LayoutParams(-1, -2));

        answerScroll = new ScrollView(context);
        answerScroll.setVisibility(View.GONE);
        answerScroll.setFillViewport(false);
        answer = new TextView(context);
        answer.setTextColor(Color.WHITE);
        answer.setTextSize(16);
        answer.setTextIsSelectable(true);
        answer.setPadding(0, dp(8), 0, dp(8));
        answerScroll.addView(answer);
        sheet.addView(answerScroll, new LinearLayout.LayoutParams(-1, dp(140)));

        retryButton = action("Повторить запрос", 0xbb175875, 0xbb394777);
        retryButton.setVisibility(View.GONE);
        retryButton.setOnClickListener(v -> {
            disposeRecognizer();
            stopSpeech();
            AssistantConversation.retry(context);
        });
        sheet.addView(retryButton, new LinearLayout.LayoutParams(-1, dp(46)));
        discardButton = action("Убрать незавершённый запрос", 0x55495c80, 0x55524b80);
        discardButton.setVisibility(View.GONE);
        discardButton.setOnClickListener(v -> {
            if (!AssistantConversation.resetDisplay(context))
                updateStatus("Не удалось убрать запрос. Повторите попытку.");
        });
        sheet.addView(discardButton, new LinearLayout.LayoutParams(-1, dp(46)));
        replayButton = action("Прослушать ответ", 0x55495c80, 0x55524b80);
        replayButton.setVisibility(View.GONE);
        replayButton.setOnClickListener(v -> {
            disposeRecognizer();
            speak(AssistantConversation.state().spoken());
        });
        sheet.addView(replayButton, new LinearLayout.LayoutParams(-1, dp(46)));
        stopSpeechButton = action("Остановить озвучивание", 0x55495c80, 0x55524b80);
        stopSpeechButton.setVisibility(View.GONE);
        stopSpeechButton.setOnClickListener(v -> {
            main.removeCallbacks(followUp);
            stopSpeech();
            updateStatus("Озвучивание остановлено");
        });
        sheet.addView(stopSpeechButton, new LinearLayout.LayoutParams(-1, dp(46)));

        speechMode = new Switch(context);
        speechMode.setText("Озвучивать ответы");
        speechMode.setTextColor(0xffd5e7ff);
        speechMode.setTextSize(13);
        speechMode.setChecked(context.getSharedPreferences("assistant_ui", Context.MODE_PRIVATE)
            .getBoolean("speak_answers", true));
        speechMode.setOnCheckedChangeListener((button, checked) -> {
            context.getSharedPreferences("assistant_ui", Context.MODE_PRIVATE).edit()
                .putBoolean("speak_answers", checked).apply();
            if (checked && visible) warmSpeech();
            if (!checked) {
                main.removeCallbacks(followUp);
                releaseSpeech();
                if (!listening && !AssistantConversation.state().busy()) updateStatus("Ответы будут показаны текстом");
            }
        });
        sheet.addView(speechMode, new LinearLayout.LayoutParams(-1, dp(44)));

        conversationMode = new Switch(context);
        conversationMode.setText("Продолжать разговор");
        conversationMode.setTextColor(0xffd5e7ff);
        conversationMode.setTextSize(13);
        conversationMode.setChecked(context.getSharedPreferences("assistant_ui", Context.MODE_PRIVATE)
            .getBoolean("continuous", false));
        conversationMode.setOnCheckedChangeListener((button, checked) -> {
            context.getSharedPreferences("assistant_ui", Context.MODE_PRIVATE).edit()
                .putBoolean("continuous", checked).apply();
            if (!checked) main.removeCallbacks(followUp);
        });
        sheet.addView(conversationMode, new LinearLayout.LayoutParams(-1, dp(44)));

        LinearLayout actions = new LinearLayout(context);
        actions.setGravity(Gravity.CENTER_VERTICAL);
        sheet.addView(actions, new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp(52)));
        listenButton = action("Слушать", 0xbb175875, 0xbb394777);
        listenButton.setOnClickListener(v -> {
            if (listening) {
                main.removeCallbacks(followUp);
                disposeRecognizer();
                updateStatus("Микрофон выключен");
            } else beginListening();
        });
        LinearLayout.LayoutParams half = new LinearLayout.LayoutParams(0, dp(52), 1f);
        half.rightMargin = dp(6);
        actions.addView(listenButton, half);

        openButton = action("История в Еве", 0xaa49386e, 0xbb503c7d);
        openButton.setOnClickListener(v -> openEva(AssistantPrompt.OPEN_HISTORY));
        LinearLayout.LayoutParams otherHalf = new LinearLayout.LayoutParams(0, dp(52), 1f);
        otherHalf.leftMargin = dp(6);
        actions.addView(openButton, otherHalf);

        Button settings = action("Настройки помощника", 0x55495c80, 0x55524b80);
        settings.setOnClickListener(v -> openEva(AssistantPrompt.OPEN_SETTINGS));
        sheet.addView(settings, new LinearLayout.LayoutParams(-1, dp(44)));

        Button close = action("Закрыть", 0x55495c80, 0x55524b80);
        close.setOnClickListener(v -> finish());
        LinearLayout.LayoutParams closeParams = new LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT, dp(46));
        closeParams.topMargin = dp(10);
        sheet.addView(close, closeParams);
        return root;
    }

    private Button action(String text, int from, int to) {
        Button button = new Button(context);
        button.setText(text);
        button.setTextSize(14);
        button.setTextColor(Color.WHITE);
        button.setAllCaps(false);
        button.setBackground(glass(18, 0x667db1ea, from, to));
        button.setStateListAnimator(null);
        return button;
    }

    private void updateStatus(String value) {
        if (status != null) {
            status.animate().cancel();
            status.setAlpha(0.65f);
            status.setText(value);
            status.animate().alpha(1f).setDuration(220).start();
        }
    }

    @Override public void onShow(Bundle args, int flags) {
        super.onShow(args, flags);
        visible = true;
        if (speechMode != null && speechMode.isChecked()) warmSpeech();
        Window window = getWindow().getWindow();
        if (window != null) {
            window.setGravity(Gravity.BOTTOM);
            window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            window.setLayout(WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.WRAP_CONTENT);
        }
        if (card != null) {
            card.setAlpha(0f);
            card.setTranslationY(dp(48));
            card.animate().alpha(1f).translationY(0f).setDuration(340).start();
        }
        if (orb != null) orb.start();
        if (modelLabel != null) modelLabel.setText(AssistantProfile.read(context).description()
            + (AssistantProfile.preferences(context).getBoolean(AssistantProfile.QUICK, false) ? " · быстрый режим" : ""));
        AssistantConversation.restore(context);
        seenAnswer = AssistantConversation.state().answerId();
        AssistantConversation.observe(observer);
        renderTurn();
        if (!AssistantConversation.state().busy() && !AssistantConversation.state().failed()) {
            beginListening();
        }
    }

    private void beginListening() {
        main.removeCallbacks(followUp);
        if (!visible || listening || AssistantConversation.state().busy()
                || AssistantConversation.state().failed()) return;
        stopSpeech();
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO)
                != PackageManager.PERMISSION_GRANTED) {
            updateStatus("Разрешите микрофон в настройках Евы");
            return;
        }
        if (!SpeechRecognizer.isRecognitionAvailable(context)) {
            updateStatus("Служба распознавания речи недоступна");
            return;
        }
        disposeRecognizer();
        try {
            recognizer = SpeechRecognizer.createSpeechRecognizer(context);
            final long epoch = recognitionEpoch.next();
            recognizer.setRecognitionListener(new RecognitionListener() {
                private boolean active() { return visible && listening && recognitionEpoch.current(epoch); }
                @Override public void onReadyForSpeech(Bundle p) { if (active()) EvaAssistantSession.this.onReadyForSpeech(p); }
                @Override public void onBeginningOfSpeech() { if (active()) EvaAssistantSession.this.onBeginningOfSpeech(); }
                @Override public void onRmsChanged(float rms) { if (active()) EvaAssistantSession.this.onRmsChanged(rms); }
                @Override public void onBufferReceived(byte[] buffer) { if (active()) EvaAssistantSession.this.onBufferReceived(buffer); }
                @Override public void onEndOfSpeech() { if (active()) EvaAssistantSession.this.onEndOfSpeech(); }
                @Override public void onError(int error) { if (active()) EvaAssistantSession.this.onError(error); }
                @Override public void onResults(Bundle result) { if (active()) EvaAssistantSession.this.onResults(result); }
                @Override public void onPartialResults(Bundle result) { if (active()) EvaAssistantSession.this.onPartialResults(result); }
                @Override public void onEvent(int type, Bundle p) { if (active()) EvaAssistantSession.this.onEvent(type, p); }
            });
            Intent request = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
            request.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL,
                RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
            String language = AssistantProfile.recognitionLanguage(context);
            request.putExtra(RecognizerIntent.EXTRA_LANGUAGE, language.isEmpty() ? Locale.getDefault().toLanguageTag() : language);
            request.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
            listening = true;
            if (orb != null) orb.setListening(true);
            if (listenButton != null) listenButton.setText("Остановить");
            updateStatus("Говорите, я слушаю");
            armRecognitionWatchdog("Микрофон не ответил. Нажмите «Слушать».");
            recognizer.startListening(request);
        } catch (RuntimeException error) {
            disposeRecognizer();
            updateStatus("Не удалось включить микрофон");
        }
    }

    private void clearRecognitionWatchdog() {
        if (recognitionWatchdog != null) main.removeCallbacks(recognitionWatchdog);
        recognitionWatchdog = null;
    }

    private void armRecognitionWatchdog(String message) {
        clearRecognitionWatchdog();
        recognitionWatchdog = () -> {
            if (!visible || !listening) return;
            disposeRecognizer();
            updateStatus(message);
        };
        main.postDelayed(recognitionWatchdog, 12000);
    }

    private void disposeRecognizer() {
        listening = false;
        recognitionEpoch.invalidate();
        clearRecognitionWatchdog();
        if (orb != null) orb.setListening(false);
        if (listenButton != null) listenButton.setText("Слушать");
        SpeechRecognizer old = recognizer;
        recognizer = null;
        if (old != null) {
            try { old.cancel(); } catch (RuntimeException ignored) {}
            try { old.destroy(); } catch (RuntimeException ignored) {}
        }
    }

    private void openEva(String action) {
        if (AssistantConversation.state().busy()) return;
        main.removeCallbacks(followUp);
        disposeRecognizer();
        stopSpeech();
        Intent intent = new Intent(context, MainActivity.class);
        intent.setAction(action);
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK
            | Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        try {
            startAssistantActivity(intent);
            finish();
        } catch (RuntimeException primary) {
            try {
                context.startActivity(intent);
                finish();
            } catch (RuntimeException fallback) {
                updateStatus("Не удалось открыть Еву. Попробуйте ещё раз.");
            }
        }
    }

    private void renderTurn() {
        if (!visible || transcript == null) return;
        AssistantTurnState state = AssistantConversation.state();
        transcript.setText(state.prompt().isEmpty() ? "" : "Вы: " + state.prompt());
        transcript.setVisibility(state.prompt().isEmpty() ? View.GONE : View.VISIBLE);
        answer.setText(state.answer());
        answerScroll.setVisibility(state.answer().isEmpty() ? View.GONE : View.VISIBLE);
        if (!state.answer().isEmpty()) answerScroll.scrollTo(0, 0);
        retryButton.setVisibility(state.failed() ? View.VISIBLE : View.GONE);
        discardButton.setVisibility(state.failed() ? View.VISIBLE : View.GONE);
        replayButton.setVisibility(state.spoken().isEmpty() || speaking ? View.GONE : View.VISIBLE);
        listenButton.setEnabled(!state.busy() && !state.failed());
        openButton.setEnabled(!state.busy());
        if (!listening && !speaking) updateStatus(state.status());
        if (orb != null && !listening) orb.setListening(state.busy() || speaking);
        if (!state.answerId().isEmpty() && !state.answerId().equals(seenAnswer)) {
            seenAnswer = state.answerId();
            if (speechMode == null || speechMode.isChecked()) speak(state.spoken());
        }
    }

    private void warmSpeech() {
        if (!visible || tts != null) return;
        final int engine = ++engineGeneration;
        try {
            tts = new TextToSpeech(context.getApplicationContext(), result -> main.post(() -> {
                if (!visible || engine != engineGeneration || tts == null) return;
                if (result != TextToSpeech.SUCCESS) {
                    if (speaking) failSpeech(speechGeneration, "Озвучивание недоступно. Ответ на экране.");
                    else releaseSpeech();
                    return;
                }
                ttsReady = true;
                try {
                    tts.setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_ASSISTANT)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build());
                } catch (RuntimeException ignored) {}
                if (speaking && !pendingSpeech.isEmpty()) enqueueSpeech(speechGeneration);
            }));
        } catch (RuntimeException error) {
            if (speaking) failSpeech(speechGeneration, "Озвучивание недоступно. Ответ на экране.");
            else releaseSpeech();
        }
    }

    private void speak(String text) {
        if (!visible || text.isEmpty()) return;
        main.removeCallbacks(followUp);
        stopSpeech();
        final int generation = speechGeneration;
        speaking = true;
        pendingSpeech = text;
        updateStatus("Ева отвечает");
        if (orb != null) orb.setListening(true);
        updateSpeechButtons();
        armSpeechWatchdog(generation, 12000, "Синтезатор речи не ответил. Ответ на экране.");
        if (ttsReady) enqueueSpeech(generation);
        else warmSpeech();
    }

    private void enqueueSpeech(int generation) {
        if (!visible || generation != speechGeneration || !speaking || !ttsReady || tts == null) return;
        String text = pendingSpeech;
        pendingSpeech = "";
        try {
            Locale language = text.codePoints().anyMatch(cp ->
                Character.UnicodeScript.of(cp) == Character.UnicodeScript.CYRILLIC)
                ? Locale.forLanguageTag("ru-RU") : Locale.getDefault();
            if (tts.setLanguage(language) < TextToSpeech.LANG_AVAILABLE) {
                speechEnded(generation, "Язык озвучивания недоступен. Ответ на экране.");
                return;
            }
            // Small chunks start playback sooner and keep interruptions responsive.
            java.util.List<String> chunks = AssistantPrompt.speechChunks(text,
                Math.min(320, TextToSpeech.getMaxSpeechInputLength()));
            if (chunks.isEmpty()) {
                speechEnded(generation, "Ответ на экране");
                return;
            }
            String prefix = generation + ":";
            String last = prefix + (chunks.size() - 1);
            tts.setOnUtteranceProgressListener(new UtteranceProgressListener() {
                @Override public void onStart(String id) {
                    if (id != null && id.startsWith(prefix)) main.post(() -> armPlaybackWatchdog(generation));
                }
                @Override public void onDone(String id) {
                    if (id == null || !id.startsWith(prefix)) return;
                    main.post(() -> {
                        if (last.equals(id)) speechCompleted(generation);
                        else armPlaybackWatchdog(generation);
                    });
                }
                @Override public void onError(String id) {
                    if (id != null && id.startsWith(prefix))
                        main.post(() -> failSpeech(generation, "Озвучивание недоступно. Ответ на экране."));
                }
                @Override public void onStop(String id, boolean interrupted) {
                    if (id != null && id.startsWith(prefix))
                        main.post(() -> speechEnded(generation, "Озвучивание прервано. Ответ на экране."));
                }
            });
            armPlaybackWatchdog(generation);
            for (int i = 0; i < chunks.size(); i++) {
                if (tts.speak(chunks.get(i), i == 0 ? TextToSpeech.QUEUE_FLUSH : TextToSpeech.QUEUE_ADD,
                        null, prefix + i) != TextToSpeech.SUCCESS) {
                    failSpeech(generation, "Озвучивание недоступно. Ответ на экране.");
                    return;
                }
            }
        } catch (RuntimeException error) {
            failSpeech(generation, "Озвучивание недоступно. Ответ на экране.");
        }
    }

    private void armPlaybackWatchdog(int generation) {
        armSpeechWatchdog(generation, 90000, "Озвучивание остановилось. Ответ на экране.");
    }

    private void armSpeechWatchdog(int generation, long delay, String message) {
        if (!visible || generation != speechGeneration || !speaking) return;
        clearSpeechWatchdog();
        speechWatchdog = () -> failSpeech(generation, message);
        main.postDelayed(speechWatchdog, delay);
    }

    private void clearSpeechWatchdog() {
        if (speechWatchdog != null) main.removeCallbacks(speechWatchdog);
        speechWatchdog = null;
    }

    private void speechCompleted(int generation) {
        if (generation != speechGeneration) return;
        speechEnded(generation, "Готова к следующему вопросу");
        if (visible && conversationMode != null && conversationMode.isChecked()
                && !AssistantConversation.state().busy() && !AssistantConversation.state().failed()) {
            main.removeCallbacks(followUp);
            main.postDelayed(followUp, 450);
        }
    }

    private void speechEnded(int generation, String message) {
        if (generation != speechGeneration) return;
        stopSpeech();
        if (visible) updateStatus(message);
    }

    private void failSpeech(int generation, String message) {
        if (generation != speechGeneration) return;
        releaseSpeech();
        if (visible) updateStatus(message);
    }

    private void updateSpeechButtons() {
        if (stopSpeechButton != null) stopSpeechButton.setVisibility(speaking ? View.VISIBLE : View.GONE);
        if (replayButton != null) replayButton.setVisibility(
            !speaking && !AssistantConversation.state().spoken().isEmpty() ? View.VISIBLE : View.GONE);
    }

    private void stopSpeech() {
        speechGeneration++;
        speaking = false;
        pendingSpeech = "";
        clearSpeechWatchdog();
        if (ttsReady && tts != null) {
            try { tts.stop(); } catch (RuntimeException ignored) {}
        }
        updateSpeechButtons();
        if (orb != null && !listening) orb.setListening(AssistantConversation.state().busy());
    }

    private void releaseSpeech() {
        stopSpeech();
        engineGeneration++;
        ttsReady = false;
        TextToSpeech old = tts;
        tts = null;
        if (old != null) {
            try { old.shutdown(); } catch (RuntimeException ignored) {}
        }
    }

    @Override public void onHide() {
        visible = false;
        main.removeCallbacks(followUp);
        AssistantConversation.removeObserver(observer);
        disposeRecognizer();
        releaseSpeech();
        if (orb != null) orb.stop();
        if (card != null) card.animate().cancel();
        super.onHide();
    }

    @Override public void onDestroy() {
        visible = false;
        main.removeCallbacks(followUp);
        AssistantConversation.removeObserver(observer);
        disposeRecognizer();
        releaseSpeech();
        if (orb != null) orb.stop();
        if (card != null) card.animate().cancel();
        super.onDestroy();
    }

    @Override public void onReadyForSpeech(Bundle params) { if (visible && listening) { clearRecognitionWatchdog(); updateStatus("Говорите, я слушаю"); } }
    @Override public void onBeginningOfSpeech() { if (visible && listening) { clearRecognitionWatchdog(); updateStatus("Слышу вас…"); } }
    @Override public void onRmsChanged(float rmsdB) {
        if (visible && listening && orb != null) orb.setLevel(Math.max(0f, Math.min(1f, (rmsdB + 2f) / 12f)));
    }
    @Override public void onBufferReceived(byte[] buffer) {}
    @Override public void onEndOfSpeech() {
        if (visible && listening) {
            updateStatus("Распознаю сказанное…");
            armRecognitionWatchdog("Распознавание не завершилось. Нажмите «Слушать».");
        }
    }
    @Override public void onError(int error) {
        if (!visible || !listening) return;
        disposeRecognizer();
        switch (error) {
            case SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS:
                updateStatus("Нет разрешения на микрофон."); break;
            case SpeechRecognizer.ERROR_NETWORK: case SpeechRecognizer.ERROR_NETWORK_TIMEOUT:
                updateStatus("Служба распознавания не подключилась к сети."); break;
            case SpeechRecognizer.ERROR_RECOGNIZER_BUSY:
                updateStatus("Микрофон занят. Попробуйте ещё раз."); break;
            case SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED: case SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE:
                updateStatus("Выбранный язык распознавания недоступен."); break;
            default: updateStatus("Не расслышала. Нажмите «Слушать»");
        }
    }
    @Override public void onResults(Bundle results) {
        if (!visible || !listening) return;
        ArrayList<String> alternatives = results == null ? null :
            results.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        String prompt = AssistantPrompt.normalize(
            alternatives == null || alternatives.isEmpty() ? "" : alternatives.get(0));
        if (prompt.isEmpty()) {
            disposeRecognizer();
            updateStatus("Повторите запрос, пожалуйста");
        } else {
            disposeRecognizer();
            if (!handlePhoneCommand(prompt)) AssistantConversation.submit(context, prompt);
        }
    }
    private boolean handlePhoneCommand(String prompt) {
        AssistantPhoneActions.Result command = AssistantPhoneActions.resolve(context, prompt);
        if (command == null) return false;
        if (command.intent == null) {
            AssistantConversation.localResult(prompt, command.message, command.completed);
            return true;
        }
        main.removeCallbacks(followUp);
        stopSpeech();
        command.intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        try {
            startAssistantActivity(command.intent);
            finish();
        } catch (RuntimeException primary) {
            try {
                context.startActivity(command.intent);
                finish();
            } catch (RuntimeException fallback) {
                updateStatus("Не удалось открыть приложение или системный экран.");
            }
        }
        return true;
    }

    @Override public void onPartialResults(Bundle partialResults) {
        if (!visible || !listening) return;
        ArrayList<String> alternatives = partialResults == null ? null :
            partialResults.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        if (alternatives != null && !alternatives.isEmpty()) {
            String partial = AssistantPrompt.normalize(alternatives.get(0));
            if (!partial.isEmpty()) updateStatus(partial);
        }
    }
    @Override public void onEvent(int eventType, Bundle params) {}

    /** Lightweight animated voice indicator; no drawable assets or GIF playback. */
    private static final class VoiceOrb extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final ValueAnimator pulse = ValueAnimator.ofFloat(0f, 1f);
        private float phase;
        private float level;
        private boolean active;
        private final int cyan = CYAN;
        private final int violet = VIOLET;

        VoiceOrb(Context context) {
            super(context);
            pulse.setDuration(1900);
            pulse.setRepeatCount(ValueAnimator.INFINITE);
            pulse.setRepeatMode(ValueAnimator.RESTART);
            pulse.addUpdateListener(animator -> {
                phase = (float) animator.getAnimatedValue();
                invalidate();
            });
        }

        void start() { if (!pulse.isStarted()) pulse.start(); }
        void stop() { pulse.cancel(); }
        void setListening(boolean value) { active = value; invalidate(); }
        void setLevel(float value) { level = level * 0.62f + value * 0.38f; invalidate(); }

        @Override protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            float density = getResources().getDisplayMetrics().density;
            float cx = getWidth() / 2f;
            float cy = getHeight() * 0.47f;
            float r = Math.min(getWidth() * 0.29f, 55f * density);
            float breathe = (float) Math.sin(phase * 2f * Math.PI);
            float radius = r * (1f + 0.035f * breathe + (active ? level * 0.06f : 0f));

            for (int i = 3; i >= 1; i--) {
                paint.setShader(null);
                paint.setStyle(Paint.Style.STROKE);
                paint.setStrokeWidth(1.2f * density);
                paint.setColor(Color.argb((int) (44 * (1f - phase)), 94, 204, 255));
                canvas.drawCircle(cx, cy, radius + (10f + i * 12f + phase * 14f) * density, paint);
            }
            paint.setStyle(Paint.Style.FILL);
            paint.setShader(new RadialGradient(cx - radius * 0.33f, cy - radius * 0.36f,
                radius * 1.65f, new int[]{0xcc54d8ff, 0xa53e66b4, 0xbb7650a8},
                null, Shader.TileMode.CLAMP));
            canvas.drawCircle(cx, cy, radius, paint);
            paint.setShader(null);
            paint.setColor(0x99a8edff);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(2f * density);
            canvas.drawCircle(cx, cy, radius - density, paint);
            paint.setStyle(Paint.Style.FILL);

            paint.setColor(Color.WHITE);
            paint.setStrokeWidth(3.2f * density);
            paint.setStrokeCap(Paint.Cap.ROUND);
            paint.setStyle(Paint.Style.STROKE);
            android.graphics.RectF capsule = new android.graphics.RectF(
                cx - 9f * density, cy - 20f * density,
                cx + 9f * density, cy + 10f * density);
            canvas.drawRoundRect(capsule, 9f * density, 9f * density, paint);
            canvas.drawArc(cx - 17f * density, cy - 7f * density,
                cx + 17f * density, cy + 19f * density, 0f, 180f, false, paint);
            canvas.drawLine(cx, cy + 19f * density, cx, cy + 28f * density, paint);
            canvas.drawLine(cx - 10f * density, cy + 28f * density,
                cx + 10f * density, cy + 28f * density, paint);
            paint.setStyle(Paint.Style.FILL);

            float waveformY = getHeight() - 13f * density;
            float startX = cx - 63f * density;
            for (int i = 0; i < 21; i++) {
                float normalized = Math.abs(i - 10) / 10f;
                float motion = Math.abs((float) Math.sin(phase * 2f * Math.PI + i * 0.55f));
                float height = (3f + (1f - normalized) * (4f + 13f *
                    (active ? Math.max(0.25f, level) : 0.18f) * motion)) * density;
                paint.setColor(i < 11 ? cyan : violet);
                paint.setAlpha(105 + (int) (85 * (1f - normalized)));
                canvas.drawRoundRect(startX + i * 6.3f * density, waveformY - height,
                    startX + (i * 6.3f + 3.2f) * density, waveformY + height,
                    2f * density, 2f * density, paint);
            }
            paint.setAlpha(255);
        }
    }
}
