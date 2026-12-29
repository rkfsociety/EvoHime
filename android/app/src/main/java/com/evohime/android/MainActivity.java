package com.evohime.android;

import android.app.Activity;
import android.os.Bundle;
import android.content.Intent;
import android.net.Uri;
import android.graphics.Color;
import android.widget.*;
import android.view.View;
import android.view.Gravity;
import android.graphics.drawable.GradientDrawable;
import android.view.WindowInsets;
import android.text.Editable;
import android.text.TextWatcher;
import org.json.*;
import java.net.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;

public final class MainActivity extends Activity {
    private TextView status, nativeStatus, homeState, hiveState, agentsState;
    private TextView hiveMapProject,hiveMapCaption;
    private HiveCityDiagram hiveMap;
    private String hiveMapProjectId="";
    private boolean hiveMapEnglish;
    private long hiveMapAt;
    private LinearLayout pages, moduleRows, moduleOverviewRows, hiveRows, agentRows, memoryRows, deviceRows;
    private LinearLayout developerContent;
    private EvaDialog developerDialog;
    private TextView memoryStatus, deviceStatus;
    private EditText memoryInput;
    private Button memoryAdd, memoryRefresh, deviceAdd, deviceStop, deviceRefresh;
    private boolean memoryBusy, memoryLoaded, deviceBusy, deviceLoaded;
    private DeviceHubPresentation.Snapshot deviceSnapshot;
    private Runnable deviceSummaryRefresh;
    private String githubSession="";
    private boolean githubAccountBusy;




    private TextView githubStatus,githubLastResult;
    private EditText githubToken;
    private Button githubConnect,githubDisconnect,githubBrowser,githubManual;
    private GithubDeviceLogin githubLogin;
    private EvaDialog githubLoginDialog;
    private boolean githubManualVisible;
    private CheckBox githubEnabled;
    private ChatCatalog catalog;
    /** All mutable chat UI and task state belongs to one exact conversation ID. */
    private final class ChatRuntime {
        final String id;
        final ChatSendQueue sendQueue=new ChatSendQueue();
        final ChatWorkMode.Session accessMode=new ChatWorkMode.Session();
        final LinearLayout messages;
        final java.util.HashMap<String,ChatActivityPanel> turnJournals=new java.util.HashMap<>();
        final java.util.IdentityHashMap<TextView,ChatActivityPanel> messageJournals=new java.util.IdentityHashMap<>();
        final java.util.IdentityHashMap<ChatSendQueue.Item,TextView> pendingBubbles=new java.util.IdentityHashMap<>();
        final java.util.IdentityHashMap<ChatSendQueue.Item,View> pendingActions=new java.util.IdentityHashMap<>();
        final java.util.IdentityHashMap<ChatSendQueue.Item,ChatActivityPanel> failedActivity=new java.util.IdentityHashMap<>();
        final java.util.IdentityHashMap<ChatSendQueue.Item,JSONObject> retryActivity=new java.util.IdentityHashMap<>();
        final java.util.LinkedHashMap<ChatPendingDrafts.Entry,View> recoveredCards=new java.util.LinkedHashMap<>();
        boolean githubReview,githubPublishing,chatBusy,historyLoading,historyReady,stopRequested,companionPartial;
        LinearLayout githubReviewCard,githubReviewBody,resumeCard;
        TextView githubReviewState,emptyChat;
        ChatSendQueue.Item githubReviewItem,activeTurn;
        ChatActivityPanel activeJournal,lastJournal;
        EvaCompanionState companionMood=EvaCompanionState.IDLE;
        String companionChatId="",pausedQueueError="",renderedChatId="";
        View interruptedRecovery,recoveredQueueHeader;
        Button recoveryResumeButton,recoveredQueueAction;
        RouterProvider provider;
        ChatEffort effort;
        final java.util.EnumMap<RouterProvider,String> models=new java.util.EnumMap<>(RouterProvider.class);
        int historyGeneration,scrollY,scheduledHistoryScroll=-1;
        long scheduledObservedAt;
        boolean scheduledRunning;
        String scheduledAnchor="";
        byte[] scheduledHistoryDigest;
        final java.util.LinkedHashMap<String,View> historyAnchors=new java.util.LinkedHashMap<>();
        ChatRuntime(String id){
            this.id=id;
            android.content.SharedPreferences prefs=getPreferences(0),routePrefs=chatRoutePreferences();
            provider=RouterProvider.fromId(routePrefs.getString(id+":provider",prefs.getString("active_provider","literouter")));
            effort=ChatEffort.fromId(routePrefs.getString(id+":effort",prefs.getString("chat_reasoning_effort","auto")));
            for(RouterProvider route:RouterProvider.values())
                models.put(route,routePrefs.getString(id+":model:"+route.id,prefs.getString(route.modelPref(),"")));
            messages=vertical();messages.setPadding(dp(2),dp(4),dp(2),dp(12));
            messages.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or,ob)->{if(ui==this)refreshJumpToLatest();});
            companionChatId=id;
        }
        boolean working(){return chatBusy||githubReview||!sendQueue.isEmpty();}
    }
    private final java.util.LinkedHashMap<String,ChatRuntime> chats=new java.util.LinkedHashMap<>();
    private final ChatDispatchSlots dispatchSlots=new ChatDispatchSlots();
    private ChatRuntime ui;
    private ChatRuntime runtimeFor(String id){return chats.computeIfAbsent(id,key->new ChatRuntime(key));}
    private boolean anyChatWork(){for(ChatRuntime run:chats.values())if(run.working())return true;return false;}
    private ChatRuntime runtimeIfPresent(String id){return chats.get(id);}
    private android.content.SharedPreferences chatRoutePreferences(){return getSharedPreferences("chat_routes",MODE_PRIVATE);}
    private String chatModel(RouterProvider route){return ui.models.getOrDefault(route,"");}
    private void saveChatRoute(){
        if(ui.id.isEmpty()||catalog.scheduledChat(ui.id))return;
        android.content.SharedPreferences.Editor edit=chatRoutePreferences().edit()
            .putString(ui.id+":provider",ui.provider.id).putString(ui.id+":effort",ui.effort.id);
        for(RouterProvider route:RouterProvider.values())edit.putString(ui.id+":model:"+route.id,chatModel(route));
        edit.apply();
    }
    private void removeChatRoute(String id){
        android.content.SharedPreferences.Editor edit=chatRoutePreferences().edit()
            .remove(id+":provider").remove(id+":effort");
        for(RouterProvider route:RouterProvider.values())edit.remove(id+":model:"+route.id);
        edit.apply();
    }
    private boolean providerInUse(RouterProvider route){
        for(ChatRuntime run:chats.values())if(run.sendQueue.containsProvider(route))return true;
        return false;
    }


    private TextView projectTitle, chatTitle, hiveProjects;

    private ScrollView messageScroll;
    private Button jumpToLatest;
    private EditText composer;
    private LinearLayout composerControls;
    private TextView scheduledReadOnlyHint;
    private LinearLayout replyBanner;
    private TextView replyBannerText;
    // One geometry scale for the glass shell and its interactive surfaces.
    private static final int PANEL_RADIUS=16, CONTROL_RADIUS=12, ROW_RADIUS=10;
    // Native projection of the effective Windows dark palette (styles.css + interface-finish.css).
    private static final int CANVAS=0xff14111d, TEXT=0xffeeeaf5, MUTED=0xffb6aec5, ACCENT=0xff8d82e8;
    private static final int SURFACE=0xff251e30, INPUT=0xff1d1928, BORDER=0x33d3c1ff, BORDER_SOFT=0x1ad3c1ff;
    private static final int ACCENT_SOFT=0x2e8d82e8;
    private static final int TOUCH_SIZE=48, SPACE=8, SMALL_SPACE=4;
    private Button composerProvider,composerModel,composerEffort;
    private ImageButton composerAccess,chatExport;
    private Button attachmentButton;
    private HorizontalScrollView attachmentScroll;
    private LinearLayout attachmentRows;
    private ChatAttachmentDrafts attachmentDrafts;
    private String attachmentPickerChat="",attachmentReadingChat="";
    private static final int ATTACH_PHOTO_REQUEST=7346,ATTACH_CAMERA_REQUEST=7347,ATTACH_CAMERA_PERMISSION=7348;
    private ChatImageDrafts imageDrafts;
    private final java.util.Map<String,ChatImageDrafts.Image> imageDraftCache=new java.util.HashMap<>();
    private final java.util.Set<String> loadedImageDrafts=new java.util.HashSet<>(),brokenImageDrafts=new java.util.HashSet<>();
    private final java.util.Set<String> visionModels=new java.util.HashSet<>();
    private RouterProvider visionCatalogProvider;
    private String cameraPermissionChat="";
    private Uri cameraCaptureUri;
    private int attachmentPickerType;
    private final java.util.Set<String> importPollScheduled=new java.util.HashSet<>();
    private static final int ATTACH_DOCUMENT_REQUEST=7345;

    private final HashSet<String> accessPersistenceFailed=new HashSet<>();
    private LinearLayout composerMenuHeader;
    private enum ComposerMenu { NONE, PROVIDER, MODEL, EFFORT, ACCESS }
    private ComposerMenu openMenu=ComposerMenu.NONE;
    private FrameLayout chatBody;
    private LinearLayout composerMenuPanel,mainNavigation;
    private TextView appHeading,appSubtitle,modelMenuStatus;
    private EditText modelSearch;
    private ListView modelMenuList;
    private Button modelMenuRefresh;
    private final ArrayList<Button> modelTierChips=new ArrayList<>();
    private List<String> visibleMenuModels=Collections.emptyList();
    private ModelTierFilter.MenuTier modelMenuTier=ModelTierFilter.MenuTier.FREE;
    private boolean imeVisible;

    private Button send;
    private ScrollView homeScroll;
    private LinearLayout homeProjects, homeRecent, chatPane;
    private EditText homeSearch;
    private TextView homeBusyState;
    private final java.util.Map<TextView,String> homeChatStatuses=new java.util.HashMap<>();
    private final ArrayList<Button> homeChatCreates=new ArrayList<>();
    private final ArrayList<Button> homeActions=new ArrayList<>();
    private final java.util.Map<Button,String> homeChatMenus=new java.util.HashMap<>();
    private final java.util.Map<Button,String> homeChatOpens=new java.util.HashMap<>();
    private final HashSet<String> deletingChats=new HashSet<>();
    private final HashSet<String> ciChecksInFlight=new HashSet<>();
    private final HashSet<String> expandedProjects=new HashSet<>();
    private int homeHeaderActionCount;
    private TextView chatStatus;

    private EvaCompanionView evaCompanion;
    private LinearLayout companionStage;
    private TextView companionSpeech;

    private ChatActivityPanel openJournal;
    private LinearLayout journalBox;
    private ScrollView journalScroll;





    private static final int COPY_MESSAGE_ACTION=6043, CANCEL_WAITING_ACTION=6044, JOURNAL_ACTION=6045;
    private boolean chatExportBusy;






    private Button retryQueue,cancelQueue;









    private final HashSet<String> expandedArchives=new HashSet<>();
    private final java.util.ArrayList<View> screens=new java.util.ArrayList<>();
    private final java.util.ArrayList<TextView> tabs=new java.util.ArrayList<>();
    private Button check, download;
    private TextView coreSummary, storageSummary, hiveSummary;
    private boolean coreChanging, coreMonitoring;
    private final android.os.Handler coreHandler=new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable coreCheck=()->ensureCore();
    private EditText apiKeyInput;
    private Button saveKey;
    private Spinner providerPicker;
    private ProviderSelection providerSelection=new ProviderSelection(RouterProvider.LITEROUTER,RouterProvider.LITEROUTER);
    private Button changeKey;
    private boolean editingKey;
    private final HashSet<String> routFreeModels=new HashSet<>();
    private TextView providerKeyState;
    private LinearLayout liteRouterAccountPanel, providerAccountPanel;
    private TextView providerAccountSummary;
    private Button providerAccountRefresh,providerAccountCabinet;
    private int providerAccountGeneration;
    private boolean sendShowsStop;
    private Runnable liteRouterReload,liteRouterFetch;
    private JSONObject liteRouterSnapshot;
    private String liteRouterScopeSlot="",liteRouterScopeRevision="";
    private boolean liteRouterFetching,liteRouterRefreshFailed;
    private long liteRouterFetchStarted=-60_000L;
    private TextView chatLiteRouterQuota;
    private static final long CHAT_QUOTA_REFRESH_MS=60_000L;
    private final Runnable chatQuotaTick=this::syncChatLiteRouterQuota;
    private final java.util.concurrent.atomic.AtomicInteger liteRouterAccountRequest=new java.util.concurrent.atomic.AtomicInteger();
    private LinearLayout providerSettingsBody;
    private Runnable providerSettingsSummary,assistantSettingsSummary,githubSettingsSummary;
    private String modelCatalogError="";
    private final ArrayList<String> modelCatalog = new ArrayList<>();
    private boolean providerKeySaved;
    private boolean tlsVerifierReady;
    private final String tlsVerifierError = "Не удалось настроить защищённое соединение.";
    private boolean modelCatalogLoaded;
    private final ModelCatalogRequests catalogRequests=new ModelCatalogRequests();
    private AndroidUpdate asset;
    private static final int UPDATE_PERMISSION_REQUEST=7342;
    private File verifiedUpdateFile;
    private AndroidUpdate verifiedMetadata;
    private boolean updatePermissionPending,updateInstalling;
    private android.widget.ProgressBar updateProgress;
    private boolean busy,updateForeground;
    private LinearLayout updateBanner,updateBody;
    private TextView updateTitle,updateBannerText,updateDetails,updateNotes,updateVersions;
    private Button updateBannerAction;
    private String updateMessage="Проверка ещё не выполнена",updateChangeLog="",dismissedUpdate="";
    private long updateCheckedAt;
    private long nextUpdateCheck;
    private final android.os.Handler updateHandler=new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable updateTick=this::pollUpdates;
    private static final AndroidUpdateChecks UPDATE_CHECKS=new AndroidUpdateChecks();
    private static final String UPDATE_NOTICE="com.evohime.android.OPEN_UPDATE";
    private TextView assistantState;
    private LinearLayout assistantSettingsBody;
    private static final int ASSISTANT_MIC_REQUEST=7341, ASSISTANT_TORCH_REQUEST=7343;
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        boolean liveNavigation=state!=null&&MobileNavigation.liveRecreation(
            state.getString("navigation_session"),MobileNavigation.processSession());
        if(state!=null){diagnosticSince=state.getLong("diagnosticSince",0);updatePermissionPending=state.getBoolean("update_permission_pending",false);attachmentPickerChat=state.getString("attachment_picker_chat","");attachmentPickerType=state.getInt("attachment_picker_type",attachmentPickerChat.isEmpty()?0:ATTACH_DOCUMENT_REQUEST);String capture=state.getString("camera_capture_uri","");if(!capture.isEmpty()){Uri candidate=Uri.parse(capture);if(ChatImageCameraProvider.belongsToApp(this,candidate))cameraCaptureUri=candidate;}}
        if(state!=null){
            String name=state.getString("verified_update_file","");
            if(name.matches("android-update-[0-9]+\\.apk")){
                File file=new File(getCacheDir(),name);
                if(file.isFile()){
                    try{verifiedMetadata=new AndroidUpdate(state.getString("update_version"),state.getLong("update_size"),state.getString("update_digest"));verifiedUpdateFile=file;}
                    catch(IOException ignored){}
                }
            }
        }
        DiagnosticLog.initialize(getApplicationContext());
        DiagnosticLog.record(DiagnosticLog.Event.APP_OPEN,android.os.Build.VERSION.SDK_INT);
        catalog=new ChatCatalog(getPreferences(0));
        if(!catalog.hasChat(attachmentPickerChat)){attachmentPickerChat="";attachmentPickerType=0;if(cameraCaptureUri!=null){ChatImageCameraProvider.cleanup(this,cameraCaptureUri);cameraCaptureUri=null;}}
        ui=runtimeFor(catalog.chatId());
        expandedProjects.addAll(getPreferences(0).getStringSet("home_expanded_projects",Collections.singleton(catalog.activeProject().id)));
        expandedArchives.addAll(getPreferences(0).getStringSet("home_expanded_archives",Collections.emptySet()));
        android.content.SharedPreferences draftPrefs=getSharedPreferences("chat_drafts",MODE_PRIVATE);
        pendingDrafts=new ChatPendingDrafts(new AndroidPendingDraftStore(draftPrefs));
        imageDrafts=new ChatImageDrafts(this);
        if(cameraCaptureUri==null&&!imageDrafts.anyImporting())try{ChatImageCameraProvider.pruneAbandoned(this);}catch(IOException ignored){}
        android.content.SharedPreferences attachmentPrefs=getSharedPreferences("chat_attachment_drafts",MODE_PRIVATE);
        attachmentDrafts=new ChatAttachmentDrafts(id->attachmentPrefs.getString(id,""),(id,value)->{
            android.content.SharedPreferences.Editor edit=attachmentPrefs.edit();
            if(value.isEmpty())edit.remove(id);else edit.putString(id,value);
            return edit.commit();
        });
        chatDrafts=new ChatDrafts(id->draftPrefs.getString(id,""),(id,value)->{
            android.content.SharedPreferences.Editor edit=draftPrefs.edit();
            if(value.isEmpty())edit.remove(id);else edit.putString(id,value);
            edit.apply();
        });
        android.content.SharedPreferences replyPrefs=getSharedPreferences("chat_reply_drafts",MODE_PRIVATE);
        replyDrafts=new ChatDrafts(id->replyPrefs.getString(id,""),(id,value)->{
            android.content.SharedPreferences.Editor edit=replyPrefs.edit();
            if(value.isEmpty())edit.remove(id);else edit.putString(id,value);
            edit.apply();
        });
        RouterProvider chatProvider=ui.provider;
        providerSelection=new ProviderSelection(chatProvider,RouterProvider.fromId(getPreferences(0).getString("settings_provider",chatProvider.id)));
        try {
            tlsVerifierReady = NativeBridge.initialize(getApplicationContext());
        } catch (LinkageError | RuntimeException e) {
            tlsVerifierReady = false;
        }
        // Reconcile durable schedules after native initialization, not from cached UI preferences.
        new Thread(()->HiveJobService.syncWakeups(getApplicationContext(),false),"eva-hive-restore").start();
        LinearLayout layout = new LinearLayout(this);
        layout.setOrientation(LinearLayout.VERTICAL);
        int p = dp(10);
        layout.setPadding(p,p,p,p);
        layout.setOnApplyWindowInsetsListener((v, insets) -> {
            android.graphics.Insets bars = android.os.Build.VERSION.SDK_INT >= 30 ? insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.ime()) : android.graphics.Insets.of(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(), insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
            v.setPadding(p + bars.left, p + bars.top, p + bars.right, p + bars.bottom);
            imeVisible=android.os.Build.VERSION.SDK_INT>=30&&insets.isVisible(WindowInsets.Type.ime());
            updateChatChrome();
            applyCompanionSettings();
            return insets;
        });
        layout.setBackground(new WorkspaceBackground());
        layout.setClipChildren(false);layout.setClipToPadding(false);
        TextView title = new TextView(this);
        title.setText("EvoHime"); title.setTextSize(25); title.setTypeface(android.graphics.Typeface.create("sans-serif-medium",android.graphics.Typeface.NORMAL)); title.setTextColor(TEXT);
        layout.addView(title);appHeading=title;
        TextView subtitle = new TextView(this);
        subtitle.setText("Локальный экземпляр"); subtitle.setTextColor(MUTED); subtitle.setTextSize(12);
        layout.addView(subtitle);appSubtitle=subtitle; subtitle.setPadding(0,dp(2),0,dp(8));
        pages=new LinearLayout(this); pages.setOrientation(LinearLayout.VERTICAL); layout.addView(pages,new LinearLayout.LayoutParams(-1,0,1));
        homeState=evaScreen();
        hiveState=screen("Улей","Мир Улья","Для команды специалистов начните сообщение в чате с /team и опишите задачу.");
        agentsState=screen("Агенты","Улей","Состояние агентов из локального движка.");
        // Keep legacy page ID 3 reserved so saved state and settings intents remain compatible.
        screens.add(new View(this));
        moduleRows=vertical();moduleOverviewRows=vertical();
        ScrollView settingsScroll=new ScrollView(this); settingsScroll.setFillViewport(false); settingsScroll.setVerticalScrollBarEnabled(false); screens.add(settingsScroll); pages.addView(settingsScroll,new LinearLayout.LayoutParams(-1,-1));
        LinearLayout settingsContent=new LinearLayout(this); settingsContent.setOrientation(LinearLayout.VERTICAL); settingsContent.setPadding(0,dp(8),0,dp(12)); settingsScroll.addView(settingsContent,new ScrollView.LayoutParams(-1,-2));
        addScreenHeading(settingsContent,"Управление Евой и системой","Настройки");
        addGroupHeading(settingsContent,"Подключения");
        LinearLayout assistantPanel=section(settingsContent,"Системный ассистент",11);
        assistantState=label("",13,MUTED);assistantPanel.addView(assistantState);
        Button assistantSettings=action("Выбрать Еву помощником");assistantPanel.addView(assistantSettings);
        assistantSettings.setOnClickListener(v->{
            try{startActivity(new Intent(android.provider.Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS));}
            catch(RuntimeException e){Toast.makeText(this,"Откройте настройки приложений по умолчанию вручную",Toast.LENGTH_LONG).show();}
        });
        Button microphone=action("Разрешение микрофона");assistantPanel.addView(microphone);
        microphone.setOnClickListener(v->{
            if(checkSelfPermission(android.Manifest.permission.RECORD_AUDIO)!=android.content.pm.PackageManager.PERMISSION_GRANTED)
                requestPermissions(new String[]{android.Manifest.permission.RECORD_AUDIO},ASSISTANT_MIC_REQUEST);
            else Toast.makeText(this,"Микрофон уже разрешён",Toast.LENGTH_SHORT).show();
        });
        assistantPanel.addView(label("Вызывайте Еву кнопкой или гарнитурой. Распознавание использует системную службу. Ева отвечает в панели помощника и сохраняет отдельный разговор.",12,MUTED));
        Button torchPermission=action("Разрешение фонарика");assistantPanel.addView(torchPermission);
        torchPermission.setOnClickListener(v->{
            if(checkSelfPermission(android.Manifest.permission.CAMERA)!=android.content.pm.PackageManager.PERMISSION_GRANTED)
                requestPermissions(new String[]{android.Manifest.permission.CAMERA},ASSISTANT_TORCH_REQUEST);
            else Toast.makeText(this,"Управление фонариком разрешено",Toast.LENGTH_SHORT).show();
        });
        assistantPanel.addView(label("Камера используется для фонарика или снимка по вашему явному запросу. Ева не снимает фото или видео самостоятельно.",12,MUTED));
        addAssistantProfileSettings(assistantPanel);
        styleSection(assistantPanel);assistantSettingsBody=foldSection(assistantPanel,false,()->assistantState.getText().toString(),refresh->assistantSettingsSummary=refresh);
        refreshAssistantStatus();
        LinearLayout panel=section(settingsContent,lr("Провайдеры моделей","Model providers"),3);
        providerPicker=evaSpinner();ArrayAdapter<String> providers=pickerAdapter(java.util.Arrays.asList("LiteRouter","rout.my","UnoRouter","DeepSeek"));providers.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);providerPicker.setAdapter(providers);providerPicker.setSelection(providerSelection.settings().ordinal());panel.addView(providerPicker);
        apiKeyInput=new EditText(this);apiKeyInput.setHint("Новый API-ключ");apiKeyInput.setInputType(129);apiKeyInput.setSaveEnabled(false);panel.addView(apiKeyInput);
        providerKeyState=label("",13,MUTED);panel.addView(providerKeyState);
        providerKeySaved=ProviderSecret.isSaved(this,providerSelection.settings());
        changeKey=new Button(this);changeKey.setText("Заменить ключ");panel.addView(changeKey);
        changeKey.setOnClickListener(v->{editingKey=!editingKey;apiKeyInput.setText("");renderProviderKeyState();if(editingKey)apiKeyInput.requestFocus();});
        renderProviderKeyState();
        apiKeyInput.addTextChangedListener(new TextWatcher(){
            @Override public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            @Override public void onTextChanged(CharSequence s,int start,int before,int count){renderProviderKeyState();}
            @Override public void afterTextChanged(Editable s){}
        });
        panel.addView(label(lr("Модель и провайдер для разговора выбираются в чате.","Choose the chat provider and model in the chat composer."),13,MUTED));
        buildLiteRouterAccount(panel);
        providerAccountPanel=vertical();panel.addView(providerAccountPanel);
        providerAccountSummary=label("",13,TEXT);providerAccountPanel.addView(providerAccountSummary);
        providerAccountRefresh=action(lr("Обновить данные","Refresh account"));providerAccountPanel.addView(providerAccountRefresh);
        providerAccountRefresh.setOnClickListener(v->refreshProviderAccount());
        providerAccountCabinet=action(lr("Личный кабинет","Dashboard"));providerAccountPanel.addView(providerAccountCabinet);
        providerAccountCabinet.setOnClickListener(v->{
            String url=ProviderAccountPresentation.cabinet(providerSelection.settings());
            if(url.isEmpty())return;
            try{startActivity(new Intent(Intent.ACTION_VIEW,Uri.parse(url)));}
            catch(RuntimeException ignored){Toast.makeText(this,lr("Браузер недоступен","Browser unavailable"),Toast.LENGTH_SHORT).show();}
        });
        resetProviderAccount();
        saveKey=new Button(this);saveKey.setText("Сохранить ключ");panel.addView(saveKey);renderProviderKeyState();
        saveKey.setOnClickListener(v->{try{
            String enteredKey=apiKeyInput.getText().toString().trim();
            if(enteredKey.isEmpty()){apiKeyInput.setError("Введите API-ключ");return;}
            RouterProvider edited=providerSelection.settings();
            if(providerInUse(edited)){apiKeyInput.setError(lr("Сначала завершите очередь этого провайдера","Finish this provider's chat queue first"));return;}
            ProviderSecret.save(this,edited,enteredKey);
            providerKeySaved=ProviderSecret.isSaved(this,edited);editingKey=false;apiKeyInput.setText("");renderProviderKeyState();
            if(edited==RouterProvider.LITEROUTER&&liteRouterReload!=null)liteRouterReload.run();
            resetProviderAccount();
            if(currentPage==4)refreshProviderAccount();
            if(providerSelection.affectsChatCatalog(edited)){
                invalidateChatCatalog();
                if(chatProviderKeySaved()&&openMenu==ComposerMenu.MODEL)loadModelCatalog();
            }
            refreshComposerOptions();
            String message="API-ключ сохранён в Android Keystore.";
            Toast.makeText(this,message,Toast.LENGTH_LONG).show();
        }catch(Exception e){Toast.makeText(this,"Не удалось сохранить настройки. Проверьте Android Keystore.",Toast.LENGTH_LONG).show();}});
        providerPicker.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener(){
            @Override public void onItemSelected(AdapterView<?> parent,View view,int position,long id){if(parent.getSelectedItemPosition()==position&&position>=0&&position<RouterProvider.values().length)switchSettingsProvider(RouterProvider.values()[position]);}
            @Override public void onNothingSelected(AdapterView<?> parent){}
        });
        buildGithubPanel(settingsContent);
        buildDeviceHubPanel(settingsContent);
        addGroupHeading(settingsContent,"Персонализация");buildCompanionSettings(settingsContent);buildNotificationSettings(settingsContent);buildMemoryPanel(settingsContent);
        developerContent=vertical();
        LinearLayout advanced=developerContent;
        LinearLayout corePanel=section(advanced,"Ядро и компоненты",8);
        status = new TextView(this); status.setTextColor(Color.WHITE); status.setTextSize(16);
        status.setText(updateMessage);

        coreSummary=label("●  Проверка состояния…",16,MUTED); corePanel.addView(coreSummary);
        storageSummary=label("Хранилище: проверка…",14,MUTED);corePanel.addView(storageSummary);
        hiveSummary=label("Улей: проверка…",14,MUTED);corePanel.addView(hiveSummary);
        corePanel.addView(label("Автоматический запуск и восстановление",13,MUTED));
        Button details=new Button(this);details.setText("Технические сведения ▾");corePanel.addView(details);
        nativeStatus=label("",13,MUTED);nativeStatus.setTextIsSelectable(true);nativeStatus.setVisibility(View.GONE);corePanel.addView(nativeStatus);
        details.setOnClickListener(v->{boolean open=nativeStatus.getVisibility()!=View.VISIBLE;nativeStatus.setVisibility(open?View.VISIBLE:View.GONE);details.setText(open?"Технические сведения ▴":"Технические сведения ▾");});
        corePanel.addView(moduleRows);
        addGroupHeading(settingsContent,"Приложение");
        LinearLayout updatePanel=section(settingsContent,"Обновления · "+BuildConfig.VERSION_NAME,9);
        updatePanel.setBackground(gradient(new int[]{0xc321394c,0xbb101c2c,0xcc122138},0x6066a6b9,PANEL_RADIUS));
        updateTitle=(TextView)updatePanel.getChildAt(0);
        updatePanel.addView(status);
        updateVersions=label("Установлена версия "+BuildConfig.VERSION_NAME,14,0xffdbeafe);updatePanel.addView(updateVersions);
        updateDetails=label("",12,MUTED);updatePanel.addView(updateDetails);
        updateNotes=label("",13,0xffdbeafe);updatePanel.addView(updateNotes);
        updateProgress=new android.widget.ProgressBar(this,null,android.R.attr.progressBarStyleHorizontal);
        updateProgress.setMax(100);updateProgress.setVisibility(View.GONE);updatePanel.addView(updateProgress);
        download=action("Обновить Еву");updatePanel.addView(download);
        download.setOnClickListener(v->updatePrimaryAction());
        check=action("Проверить ещё раз");updatePanel.addView(check);check.setOnClickListener(v->checkUpdates());
        updatePanel.addView(label("Ева проверяет APK и запускает установку. Android попросит подтвердить обновление и при необходимости разрешить установку из этого источника.",12,MUTED));
        updatePanel.addView(label("Канал: стабильный",12,MUTED));
        Button history=action("История обновлений");updatePanel.addView(history);
        history.setOnClickListener(v->showUpdateHistory());
        LinearLayout diagnostics=section(advanced,"Диагностика",8);
        android.widget.CheckBox traceMetricsOption=new android.widget.CheckBox(this);
        traceMetricsOption.setText("Подробный журнал запросов и инструментов");
        traceMetricsOption.setChecked(getPreferences(0).getBoolean("trace_metrics",true));
        traceMetricsOption.setOnCheckedChangeListener((v,on)->getPreferences(0).edit().putBoolean("trace_metrics",on).apply());
        diagnostics.addView(traceMetricsOption);
        Button export=action("Поделиться системными логами");diagnostics.addView(export);
        export.setOnClickListener(v->chooseDiagnosticPeriod(false));
        Button saveLogs=action("Сохранить системные логи");diagnostics.addView(saveLogs);
        saveLogs.setOnClickListener(v->chooseDiagnosticPeriod(true));
        diagnostics.addView(label(lr("Технические отчёты сохраняются отдельно от чатов вместе с подробным журналом. Без текстов сообщений, результатов инструментов и ключей; только показатели выполнения.", "Technical reports are retained separately from chats when detailed diagnostics are enabled. No messages, tool results or keys; only execution metrics."),12,MUTED));
        Button developerReport=action(lr("Отчёт разработчику","Developer report"));diagnostics.addView(developerReport);
        developerReport.setOnClickListener(v->chooseDeveloperReportPeriod());
        Button clearReports=action(lr("Очистить технические отчёты","Clear technical reports"));diagnostics.addView(clearReports);
        clearReports.setOnClickListener(v->confirmClearDeveloperReports());
        styleSection(diagnostics);stylePrimaryButton(export);
        addGroupHeading(advanced,"Подробные состояния компонентов");advanced.addView(moduleOverviewRows);
        styleSection(panel); styleSection(corePanel); styleSection(updatePanel);
        stylePrimaryButton(saveKey);stylePrimaryButton(download);
        providerSettingsBody=foldSection(panel,!providerKeySaved,()->SettingsPresentation.providerSummary(providerSelection.settings().id,providerKeySaved),refresh->providerSettingsSummary=refresh);
        foldSection(updatePanel,false);
        updateBody=(LinearLayout)updatePanel.getChildAt(1);
        updateTitle.setOnClickListener(v->{updateBody.setVisibility(updateBody.getVisibility()==View.VISIBLE?View.GONE:View.VISIBLE);renderUpdate();});
        recordInstalledVersion();renderUpdate();
        Button developer=action("Диагностика");
        developer.setTextSize(12);developer.setTextColor(MUTED);developer.setGravity(Gravity.CENTER);
        developer.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x20ffffff),null,rounded(0xffffffff,0,12)));
        developer.setContentDescription("Открыть меню диагностики");
        LinearLayout.LayoutParams developerLp=new LinearLayout.LayoutParams(-1,-2);developerLp.topMargin=dp(24);settingsContent.addView(developer,developerLp);
        developer.setOnClickListener(v->showDeveloperMenu());
        LinearLayout nav=new LinearLayout(this);mainNavigation=nav;nav.setGravity(android.view.Gravity.CENTER);nav.setPadding(dp(3),dp(3),dp(3),dp(3));nav.setBackground(rounded(0xe6251e30,BORDER_SOFT,PANEL_RADIUS));
        // Keep page IDs stable and preserve the central Eva destination.
        addTasksPage();
        for(int i=0;i<screens.size();i++)tabs.add(null);
        for(int index:MobileNavigation.order()){
            TextView tab=label(MobileNavigation.label(index),11,0xffb3c8dd);
            NavIcon icon=new NavIcon(index==MobileNavigation.TASKS?18:index);
            int size=dp(22);icon.setBounds(0,0,size,size);
            tab.setCompoundDrawables(null,icon,null,null);tab.setCompoundDrawablePadding(dp(2));
            tab.setGravity(android.view.Gravity.CENTER);tab.setPadding(dp(1),dp(3),dp(1),dp(3));tab.setFocusable(true);
            tab.setShadowLayer(0,0,0,0);
            tab.setMaxLines(1);tab.setIncludeFontPadding(false);
            tab.setAutoSizeTextTypeUniformWithConfiguration(9,11,1,android.util.TypedValue.COMPLEX_UNIT_SP);
            tab.setMinHeight(dp(54));
            tab.setEllipsize(android.text.TextUtils.TruncateAt.END);
            tab.setContentDescription(MobileNavigation.label(index));tab.setOnClickListener(v->openTab(index));tabs.set(index,tab);
            nav.addView(tab,new LinearLayout.LayoutParams(0,-2,1f));
        }
        LinearLayout.LayoutParams navParams=new LinearLayout.LayoutParams(-1,-2); navParams.topMargin=dp(8); layout.addView(nav,navParams); selectPage(MobileNavigation.initialPage(liveNavigation,state==null?0:state.getInt("page",0))); setContentView(layout);
        String launchAction=getIntent()==null?null:getIntent().getAction();
        boolean regularLaunch=!AssistantPrompt.OPEN_HISTORY.equals(launchAction)&&!AssistantPrompt.OPEN_SETTINGS.equals(launchAction)&&!EvaTaskNotice.ACTION.equals(launchAction);
        String openChat=liveNavigation?state.getString("open_chat",""):"";
        if(MobileNavigation.restoreChat(liveNavigation,regularLaunch,currentPage,catalog.chatId(),openChat)){
            restoreDraft();showSelectedChat();
        }
        consumeAssistantIntent(getIntent());
        consumeTaskNotice(getIntent());consumeUpdateIntent(getIntent());
    }
    @Override protected void onNewIntent(Intent intent){
        super.onNewIntent(intent);
        setIntent(intent);
        consumeAssistantIntent(intent);
        consumeTaskNotice(intent);consumeUpdateIntent(intent);
    }
    private void consumeTaskNotice(Intent intent){
        if(intent==null||!EvaTaskNotice.ACTION.equals(intent.getAction()))return;
        String chat=intent.getStringExtra(EvaTaskNotice.EXTRA_CHAT);
        intent.removeExtra(EvaTaskNotice.EXTRA_CHAT);intent.setAction(Intent.ACTION_MAIN);
        if(chat==null||chat.isEmpty()||deletingChats.contains(chat))return;
        if(githubAccountBusy)return;
        if(ChatCatalog.isPersonalChat(chat)&&catalog.hasPersonalChat()){openPersonalChat();return;}
        for(ChatCatalog.Item project:catalog.projects()){
            for(ChatCatalog.Item item:catalog.chats(project.id)){
                if(!chat.equals(item.id))continue;
                rememberDraft();catalog.selectProject(project.id);catalog.selectChat(item.id);
                restoreDraft();selectPage(0);showSelectedChat();return;
            }
        }
    }
    private void requestTaskNotices(boolean explicit){
        if(android.os.Build.VERSION.SDK_INT>=33&&checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                !=android.content.pm.PackageManager.PERMISSION_GRANTED){
            if(explicit||!getPreferences(0).getBoolean("task_notice_requested",false)){
                getPreferences(0).edit().putBoolean("task_notice_requested",true).apply();
                requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"},7342);
            }
        }else if(explicit){
            Intent settings=new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE,getPackageName());
            startActivity(settings);
        }
    }
    private void addAssistantProfileSettings(LinearLayout panel){
        panel.addView(label("Модель помощника",14,0xffdbeafe));
        android.content.SharedPreferences prefs=getPreferences(0);
        ArrayList<String> routes=new ArrayList<>();routes.add("Как в основном чате");
        for(RouterProvider route:RouterProvider.values())routes.add(route.title);
        Spinner routePicker=evaSpinner();routePicker.setAdapter(pickerAdapter(routes));panel.addView(routePicker);
        AssistantProfile current=AssistantProfile.read(this);
        int initial=current.independent?current.provider.ordinal()+1:0;
        routePicker.setSelection(initial);
        AutoCompleteTextView model=new AutoCompleteTextView(this);model.setSingleLine(true);model.setThreshold(1);
        model.setHint("ID модели или поиск в каталоге");styleField(model);
        model.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(256)});
        model.setText(current.independent?current.model:"");panel.addView(model);
        Button load=action("Загрузить модели провайдера");panel.addView(load);
        Spinner effort=evaSpinner();ArrayList<String> efforts=new ArrayList<>();
        for(ChatEffort option:ChatEffort.values())efforts.add(option.fullLabel);
        effort.setAdapter(pickerAdapter(efforts));effort.setSelection(current.effort.ordinal());panel.addView(effort);
        TextView routeHint=label("",12,MUTED);panel.addView(routeHint);
        final int[] previous={initial}, generation={0};
        Runnable update=()->{
            int pos=routePicker.getSelectedItemPosition();
            boolean own=pos>0;
            model.setVisibility(own?View.VISIBLE:View.GONE);load.setVisibility(own?View.VISIBLE:View.GONE);
            effort.setVisibility(own?View.VISIBLE:View.GONE);
            routeHint.setText(own?"Используется сохранённый ключ выбранного провайдера.":"Модель, провайдер и размышления наследуются из основного чата.");
        };
        routePicker.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener(){
            @Override public void onItemSelected(AdapterView<?> parent,View item,int pos,long id){
                if(pos!=previous[0]){
                    previous[0]=pos;generation[0]++;load.setEnabled(true);
                    model.dismissDropDown();model.setAdapter(null);
                    model.setText(pos>0?prefs.getString(RouterProvider.values()[pos-1].modelPref(),""):"");
                }
                update.run();
            }
            @Override public void onNothingSelected(AdapterView<?> parent){}
        });
        update.run();
        load.setOnClickListener(view->{
            int pos=routePicker.getSelectedItemPosition();
            if(pos<=0||!tlsVerifierReady)return;
            RouterProvider route=RouterProvider.values()[pos-1];
            if(!ProviderSecret.isSaved(this,route)){
                routeHint.setText("Сначала сохраните API-ключ "+route.title+".");return;
            }
            int request=++generation[0];load.setEnabled(false);routeHint.setText("Загружаю каталог…");
            new Thread(()->{
                ArrayList<String> ids=new ArrayList<>();boolean ok=false;
                try{
                    String response=NativeBridge.modelCatalog(route.id,ProviderSecret.load(this,route));
                    String body=AssistantPrompt.preparedText(response);
                    if(!body.isEmpty()){
                        JSONArray rows=new JSONArray(body);
                        for(int i=0;i<rows.length();i++)ids.add(rows.getJSONObject(i).getString("id"));
                        ok=true;
                    }
                }catch(Exception|LinkageError ignored){}
                final boolean loaded=ok;
                runOnUiThread(()->{
                    if(isDestroyed()||isFinishing()||generation[0]!=request||routePicker.getSelectedItemPosition()!=pos)return;
                    load.setEnabled(true);
                    if(!loaded||ids.isEmpty()){routeHint.setText("Каталог недоступен или пуст. Можно указать ID вручную.");return;}
                    model.setAdapter(pickerAdapter(ids));
                    routeHint.setText("Найдено моделей: "+ids.size()+". Начните вводить название или откройте список.");
                    model.requestFocus();model.showDropDown();
                });
            },"eva-assistant-catalog").start();
        });
        panel.addView(label("Язык распознавания",14,0xffdbeafe));
        String[] tags={"","ru-RU","en-US","de-DE"};
        Spinner language=evaSpinner();language.setAdapter(pickerAdapter(java.util.Arrays.asList("Язык телефона","Русский","English","Deutsch")));
        language.setSelection(java.util.Arrays.asList(tags).indexOf(AssistantProfile.recognitionLanguage(this)));
        panel.addView(language);
        Switch quick=new Switch(this);
        quick.setText("Быстрые ответы без инструментов разработчика");
        quick.setTextColor(0xffdbeafe);
        quick.setChecked(prefs.getBoolean(AssistantProfile.QUICK,false));panel.addView(quick);
        panel.addView(label("Обычные ответы не используют инструменты разработчика. Поиск в интернете настраивается отдельно.",12,MUTED));
        Switch publicSearch=new Switch(this);
        publicSearch.setText("Поиск в интернете");
        publicSearch.setTextColor(0xffdbeafe);
        publicSearch.setChecked(prefs.getBoolean(AssistantProfile.PUBLIC_SEARCH,true));panel.addView(publicSearch);
        panel.addView(label("Ева может искать актуальные сведения и читать публичные источники, в том числе в быстром режиме.",12,MUTED));
        Button save=action("Сохранить настройки помощника");stylePrimaryButton(save);panel.addView(save);
        save.setOnClickListener(view->{
            int pos=routePicker.getSelectedItemPosition(),lang=language.getSelectedItemPosition(),level=effort.getSelectedItemPosition();
            if(pos<0||lang<0||level<0)return;
            String id=model.getText().toString().trim();
            if(pos>0&&(id.isEmpty()||id.matches(".*\\s+.*"))){model.setError("Выберите или введите ID модели");return;}
            android.content.SharedPreferences.Editor edit=prefs.edit().putString(AssistantProfile.LANGUAGE,tags[lang])
                .putBoolean(AssistantProfile.QUICK,quick.isChecked())
                .putBoolean(AssistantProfile.PUBLIC_SEARCH,publicSearch.isChecked());
            if(pos==0)edit.remove(AssistantProfile.PROVIDER).remove(AssistantProfile.MODEL).remove(AssistantProfile.EFFORT);
            else edit.putString(AssistantProfile.PROVIDER,RouterProvider.values()[pos-1].id)
                .putString(AssistantProfile.MODEL,id).putString(AssistantProfile.EFFORT,ChatEffort.values()[level].id);
            if(edit.commit())routeHint.setText("Сохранено: "+AssistantProfile.read(this).description());
            else routeHint.setText("Не удалось сохранить настройки. Повторите.");
        });
        panel.addView(label("Примеры: «Поставь таймер на 5 минут», «Поставь будильник на 7:30», «Включи фонарик», «Сделай громкость 50 процентов», «Открой Telegram».",12,MUTED));
    }

    private void refreshAssistantStatus(){
        if(assistantState==null)return;
        boolean active=android.service.voice.VoiceInteractionService.isActiveService(
            this,new android.content.ComponentName(this,EvaAssistantService.class));
        boolean audio=checkSelfPermission(android.Manifest.permission.RECORD_AUDIO)==android.content.pm.PackageManager.PERMISSION_GRANTED;
        assistantState.setText((active?"Ева выбрана системным помощником.":"Ева пока не выбрана помощником.")
            +" Микрофон: "+(audio?"разрешён.":"требуется разрешение."));
        if(assistantSettingsSummary!=null)assistantSettingsSummary.run();
    }
    @Override public void onRequestPermissionsResult(int requestCode,String[] permissions,int[] grantResults){
        super.onRequestPermissionsResult(requestCode,permissions,grantResults);
        if(requestCode==ASSISTANT_MIC_REQUEST||requestCode==ASSISTANT_TORCH_REQUEST)refreshAssistantStatus();
        if(requestCode==ATTACH_CAMERA_PERMISSION){String chat=cameraPermissionChat;cameraPermissionChat="";if(grantResults.length>0&&grantResults[0]==android.content.pm.PackageManager.PERMISSION_GRANTED&&chat.equals(catalog.chatId()))chooseChatImage(true);else if(!chat.isEmpty())Toast.makeText(this,companionText("Камера недоступна без разрешения.","Camera permission was not granted."),Toast.LENGTH_SHORT).show();}
    }
    private void consumeAssistantIntent(Intent intent){
        if(intent==null)return;
        if(AssistantPrompt.OPEN_SETTINGS.equals(intent.getAction())){
            intent.setAction(Intent.ACTION_MAIN);
            selectPage(4);
            if(currentPage==4&&assistantSettingsBody!=null){
                assistantSettingsBody.setVisibility(View.VISIBLE);
                if(assistantSettingsSummary!=null)assistantSettingsSummary.run();
                assistantSettingsBody.post(()->assistantSettingsBody.requestRectangleOnScreen(
                    new android.graphics.Rect(0,0,assistantSettingsBody.getWidth(),dp(64)),false));
            }
            return;
        }
        if(!AssistantPrompt.OPEN_HISTORY.equals(intent.getAction()))return;
        intent.setAction(Intent.ACTION_MAIN);
        if(githubAccountBusy||deletingChats.contains(AssistantPrompt.CHAT_ID)||AssistantConversation.state().busy()){
            Toast.makeText(this,"История помощника доступна после завершения текущей операции.",Toast.LENGTH_LONG).show();
            return;
        }
        rememberDraft();
        catalog.openAssistantChat();
        restoreDraft();selectPage(0);showSelectedChat();
    }
    private void refreshEvaNavigation(){
        if(tabs.isEmpty()||tabs.get(0)==null)return;
        TextView eva=tabs.get(0);
        int color=dispatchSlots.count()>0?0xffb7aaff:0;
        eva.setBackground(currentPage==0?(color==0?primaryNavigation(true):rounded(ACCENT_SOFT,BORDER,ROW_RADIUS)):null);
        eva.setTextColor(color!=0?color:currentPage==0?TEXT:MUTED);
        eva.setContentDescription(color!=0?"Чаты, Ева обрабатывает запрос":"Чаты");
    }
    private final class NavIcon extends android.graphics.drawable.Drawable {
        private final int kind;
        private boolean selected;
        NavIcon(int kind){this.kind=kind;}
        @Override public boolean isStateful(){return true;}
        @Override protected boolean onStateChange(int[] states){boolean next=false;for(int state:states)if(state==android.R.attr.state_selected)next=true;if(next==selected)return false;selected=next;invalidateSelf();return true;}
        @Override public int getIntrinsicWidth(){return dp(22);}
        @Override public int getIntrinsicHeight(){return dp(22);}
        @Override public void draw(android.graphics.Canvas c){
            c.save();c.translate(getBounds().left,getBounds().top);c.scale(getBounds().width()/24f,getBounds().height()/24f);
            android.graphics.Paint p=new android.graphics.Paint(3);p.setColor(selected?ACCENT:kind==5?0xffffca65:kind==19?ACCENT:MUTED);p.setStyle(android.graphics.Paint.Style.STROKE);p.setStrokeWidth(1.7f);p.setStrokeCap(android.graphics.Paint.Cap.ROUND);

            if(kind==1){android.graphics.Path h=new android.graphics.Path();for(int i=0;i<6;i++){double a=Math.PI*i/3;float x=12+9*(float)Math.cos(a),y=12+9*(float)Math.sin(a);if(i==0)h.moveTo(x,y);else h.lineTo(x,y);}h.close();c.drawPath(h,p);c.drawCircle(12,12,4,p);}
            else if(kind==2){c.drawCircle(12,7,3,p);c.drawArc(5,12,19,24,180,180,false,p);}
            else if(kind==3){for(int x=4;x<20;x+=9)for(int y=4;y<20;y+=9)c.drawRoundRect(x,y,x+7,y+7,1,1,p);}
            else if(kind==5){android.graphics.Path h=new android.graphics.Path();h.moveTo(3,19);h.lineTo(3,5);h.lineTo(10,5);h.lineTo(12,8);h.lineTo(21,8);h.lineTo(21,19);h.close();c.drawPath(h,p);}
            else if(kind==0||kind==6){c.drawRoundRect(3,4,21,17,4,4,p);c.drawLine(8,17,5,21,p);c.drawLine(5,21,5,15,p);for(int x=8;x<=16;x+=4)c.drawCircle(x,10.5f,.5f,p);}
            else if(kind==7){c.drawOval(4,3,20,9,p);c.drawLine(4,6,4,18,p);c.drawLine(20,6,20,18,p);c.drawArc(4,15,20,21,0,180,false,p);c.drawArc(4,9,20,15,0,180,false,p);}
            else if(kind==8){c.drawRoundRect(6,6,18,18,2,2,p);c.drawRect(9,9,15,15,p);for(int x=8;x<=16;x+=4){c.drawLine(x,3,x,6,p);c.drawLine(x,18,x,21,p);c.drawLine(3,x,6,x,p);c.drawLine(18,x,21,x,p);}}
            else if(kind==9){c.drawArc(4,4,20,20,35,285,false,p);c.drawLine(20,3,20,10,p);c.drawLine(20,10,14,10,p);}
            else if(kind==11){c.drawRoundRect(9,3,15,14,3,3,p);c.drawArc(6,5,18,19,0,180,false,p);c.drawLine(12,19,12,22,p);c.drawLine(9,22,15,22,p);}
            else if(kind==12){c.drawCircle(6,5,2,p);c.drawCircle(6,19,2,p);c.drawCircle(18,5,2,p);c.drawLine(6,7,6,17,p);c.drawLine(18,7,18,9,p);c.drawArc(6,3,18,15,0,90,false,p);}
            else if(kind==13){c.drawCircle(10,10,6,p);c.drawLine(14.5f,14.5f,21,21,p);}
            else if(kind==14){c.drawCircle(5,12,2,p);c.drawCircle(19,5,2,p);c.drawCircle(19,19,2,p);c.drawLine(7,11,17,6,p);c.drawLine(7,13,17,18,p);}
            else if(kind==15){c.drawRoundRect(3,8,21,20,2,2,p);c.drawRoundRect(8,3,16,8,1,1,p);c.drawLine(3,13,21,13,p);c.drawLine(10,13,14,13,p);}
            else if(kind==16){c.drawRoundRect(3,3,10,10,1,1,p);c.drawRoundRect(14,14,21,21,1,1,p);c.drawLine(10,6.5f,17.5f,6.5f,p);c.drawLine(17.5f,6.5f,17.5f,14,p);}
            else if(kind==19){
                c.drawCircle(12,12,9,p);c.drawLine(8,12,16,12,p);c.drawLine(12,8,12,16,p);
            }
            else if(kind==18){
                c.drawRoundRect(3,4,21,21,4,4,p);
                c.drawLine(8,2,8,6,p);c.drawLine(16,2,16,6,p);c.drawLine(3,9,21,9,p);
                c.drawLine(9,15,11,17,p);c.drawLine(11,17,15,13,p);
            }
            else if(kind==17){c.drawLine(12,3,12,15,p);c.drawLine(7,10,12,15,p);c.drawLine(12,15,17,10,p);c.drawRoundRect(4,17,20,21,2,2,p);}
            else if(kind==10){android.graphics.Path h=new android.graphics.Path();h.moveTo(2,12);h.lineTo(7,12);h.lineTo(10,5);h.lineTo(14,19);h.lineTo(17,12);h.lineTo(22,12);c.drawPath(h,p);}
            else {c.drawCircle(12,12,7,p);c.drawCircle(12,12,3,p);for(int i=0;i<8;i++){double a=i*Math.PI/4;c.drawLine(12+7*(float)Math.cos(a),12+7*(float)Math.sin(a),12+10*(float)Math.cos(a),12+10*(float)Math.sin(a),p);}}
            c.restore();
        }
        @Override public void setAlpha(int a){}
        @Override public void setColorFilter(android.graphics.ColorFilter f){}
        @Override public int getOpacity(){return android.graphics.PixelFormat.TRANSLUCENT;}
    }
    private int currentPage;
    @Override public void onBackPressed(){
        if(openMenu!=ComposerMenu.NONE){closeComposerMenu();return;}
        if(currentPage==0&&chatPane.getVisibility()!=View.VISIBLE&&homeSearch!=null&&homeSearch.getVisibility()==View.VISIBLE){closeHomeSearch();return;}
        if(openJournal!=null){closeActivityJournal();return;}
        if(currentPage==MobileNavigation.TASKS&&selectedTaskRunId!=null){closeTaskRunDetail(true);return;}
        if(currentPage!=0)selectPage(0);else if(chatPane.getVisibility()==View.VISIBLE)showHome();else if(EvaBackgroundService.hasWork())moveTaskToBack(true);else super.onBackPressed();
    }
    @Override protected void onSaveInstanceState(Bundle out){
        rememberDraft();super.onSaveInstanceState(out);out.putLong("diagnosticSince",diagnosticSince);out.putString("navigation_session",MobileNavigation.processSession());out.putInt("page",currentPage);out.putString("attachment_picker_chat",attachmentPickerChat);out.putInt("attachment_picker_type",attachmentPickerType);if(cameraCaptureUri!=null)out.putString("camera_capture_uri",cameraCaptureUri.toString());
        if(verifiedUpdateFile!=null){
            out.putString("verified_update_file",verifiedUpdateFile.getName());
            if(verifiedMetadata!=null){
                out.putString("update_version",verifiedMetadata.version);
                out.putLong("update_size",verifiedMetadata.size);
                out.putString("update_digest",verifiedMetadata.digest);
            }
            out.putBoolean("update_permission_pending",updatePermissionPending);
        }
        if(currentPage==0&&chatPane.getVisibility()==View.VISIBLE)out.putString("open_chat",catalog.chatId());
    }
    private int dp(int value){return Math.round(value*getResources().getDisplayMetrics().density);}
    private void renderProviderKeyState(){
        if(providerKeyState==null)return;
        providerKeyState.setText(ProviderKeyStatus.label(providerKeySaved,apiKeyInput!=null && apiKeyInput.length()>0));
        boolean named=ProviderKeyStatus.usesNamedKeys(providerSelection.settings());
        providerKeyState.setVisibility(named?View.GONE:View.VISIBLE);
        apiKeyInput.setVisibility(!named&&(!providerKeySaved||editingKey)?View.VISIBLE:View.GONE);
        changeKey.setVisibility(!named&&providerKeySaved?View.VISIBLE:View.GONE);
        changeKey.setText(editingKey?lr("Отмена замены","Cancel replacement"):lr("Заменить ключ","Replace key"));
        if(saveKey!=null)saveKey.setVisibility(!named&&(!providerKeySaved||editingKey)?View.VISIBLE:View.GONE);
        if(providerSettingsSummary!=null)providerSettingsSummary.run();
    }
    private boolean chatProviderKeySaved(){return ProviderSecret.isSaved(this,providerSelection.chat());}
    private void switchSettingsProvider(RouterProvider next){
        if(!providerSelection.selectSettings(next))return;
        getPreferences(0).edit().putString("settings_provider",next.id).apply();
        if(providerPicker.getSelectedItemPosition()!=next.ordinal())providerPicker.setSelection(next.ordinal());
        providerKeySaved=ProviderSecret.isSaved(this,next);editingKey=false;apiKeyInput.setText("");
        if(liteRouterAccountPanel!=null)liteRouterAccountPanel.setVisibility(next==RouterProvider.LITEROUTER?View.VISIBLE:View.GONE);
        resetProviderAccount();
        renderProviderKeyState();
        if(currentPage==4)refreshProviderAccount();
        if(next==RouterProvider.LITEROUTER&&liteRouterReload!=null)liteRouterReload.run();
    }

    private void resetProviderAccount(){
        providerAccountGeneration++;
        if(providerAccountPanel==null)return;
        RouterProvider route=providerSelection.settings();
        providerAccountPanel.setVisibility(route==RouterProvider.LITEROUTER?View.GONE:View.VISIBLE);
        boolean supported=ProviderAccountPresentation.supportsSnapshot(route);
        providerAccountSummary.setText("");providerAccountSummary.setVisibility(View.GONE);
        providerAccountRefresh.setVisibility(supported?View.VISIBLE:View.GONE);
        providerAccountRefresh.setEnabled(supported&&ProviderSecret.isSaved(this,route));
        providerAccountCabinet.setVisibility(ProviderAccountPresentation.cabinet(route).isEmpty()?View.GONE:View.VISIBLE);
    }
    private void refreshProviderAccount(){
        final RouterProvider route=providerSelection.settings();
        if(providerAccountRefresh==null||!providerAccountRefresh.isEnabled()||!ProviderAccountPresentation.supportsSnapshot(route)||!ProviderSecret.isSaved(this,route)||!tlsVerifierReady)return;
        final int request=++providerAccountGeneration;
        final boolean english="en".equals(java.util.Locale.getDefault().getLanguage());
        providerAccountRefresh.setEnabled(false);providerAccountSummary.setVisibility(View.VISIBLE);
        providerAccountSummary.setText(lr("Обновление…","Refreshing…"));
        new Thread(()->{
            String summary=null;
            try{
                String response=NativeBridge.providerAccount(route.id,ProviderSecret.load(this,route));
                if(response!=null&&response.startsWith("OK\n"))
                    summary=ProviderAccountPresentation.format(route,new JSONObject(response.substring(3)),english);
            }catch(Exception|LinkageError ignored){}
            final String result=summary;
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing()||request!=providerAccountGeneration||providerSelection.settings()!=route)return;
                providerAccountRefresh.setEnabled(ProviderSecret.isSaved(this,route));
                providerAccountSummary.setText(result==null?lr("Не удалось получить данные аккаунта","Account data unavailable"):result);
            });
        },"eva-provider-account").start();
    }

    private String lr(String ru,String en){
        return LiteRouterAccountPresentation.compactLabel("en".equals(java.util.Locale.getDefault().getLanguage()),ru,en);
    }

    private void clearLiteRouterSnapshot(){
        liteRouterAccountRequest.incrementAndGet();
        liteRouterSnapshot=null;liteRouterFetching=false;liteRouterRefreshFailed=false;
        liteRouterScopeSlot="";liteRouterScopeRevision="";
        liteRouterFetchStarted=-CHAT_QUOTA_REFRESH_MS;
        renderChatLiteRouterQuota();
    }

    private boolean chatLiteRouterVisible(){
        return currentPage==0&&chatPane!=null&&chatPane.getVisibility()==View.VISIBLE&&providerSelection.chat()==RouterProvider.LITEROUTER;
    }

    private void syncChatLiteRouterQuota(){
        if(!liteRouterScopeSlot.isEmpty()&&!liteRouterScopeMatches())clearLiteRouterSnapshot();
        renderChatLiteRouterQuota();
        coreHandler.removeCallbacks(chatQuotaTick);
        if(!updateForeground||!chatLiteRouterVisible()||!LiteRouterKeys.saved(this)||liteRouterFetch==null)return;
        long elapsed=android.os.SystemClock.elapsedRealtime()-liteRouterFetchStarted;
        // Use the shared, rate-limited Core account snapshot even during a model turn.
        if(!liteRouterFetching&&elapsed>=CHAT_QUOTA_REFRESH_MS){
            liteRouterFetch.run();
            elapsed=android.os.SystemClock.elapsedRealtime()-liteRouterFetchStarted;
        }
        coreHandler.postDelayed(chatQuotaTick,Math.max(liteRouterFetching?10_000L:1_000L,CHAT_QUOTA_REFRESH_MS-elapsed));
    }

    private boolean liteRouterScopeMatches(){
        String slot=LiteRouterKeys.selected(this);
        return slot.equals(liteRouterScopeSlot)&&!liteRouterScopeRevision.isEmpty()&&liteRouterScopeRevision.equals(LiteRouterKeys.revision(this,slot));
    }

    private void renderChatLiteRouterQuota(){
        if(chatLiteRouterQuota==null)return;
        boolean visible=chatLiteRouterVisible()&&LiteRouterKeys.saved(this)&&!imeVisible;
        chatLiteRouterQuota.setVisibility(visible?View.VISIBLE:View.GONE);
        if(!visible)return;
        boolean english="en".equals(java.util.Locale.getDefault().getLanguage());
        String model=chatModel(RouterProvider.LITEROUTER);
        String text;
        if(!liteRouterScopeMatches()){
            text=liteRouterFetching?lr("Лимиты LiteRouter · загрузка…","LiteRouter limits · loading…"):lr("Лимиты LiteRouter · нет данных","LiteRouter limits · no data");
        }else if(LiteRouterAccountPresentation.chatSnapshotStale(liteRouterSnapshot,liteRouterRefreshFailed,System.currentTimeMillis())){
            text=lr("Лимиты LiteRouter · нет свежих данных","LiteRouter limits · no fresh data");
        }else if(liteRouterSnapshot==null){
            text=liteRouterFetching?lr("Лимиты LiteRouter · загрузка…","LiteRouter limits · loading…"):lr("Лимиты LiteRouter · нет данных","LiteRouter limits · no data");
        }else{
            java.util.List<LiteRouterAccountPresentation.Quota> rows=LiteRouterAccountPresentation.chatPreviewQuotas(liteRouterSnapshot,
                model.isEmpty()||RouterProvider.LITEROUTER.isFree(model,routFreeModels),english);
            StringBuilder lines=new StringBuilder();
            for(LiteRouterAccountPresentation.Quota row:rows){
                if(lines.length()>0)lines.append('\n');
                lines.append(LiteRouterAccountPresentation.chatQuotaLine(row,english));
            }
            text=lines.length()==0?lr("Лимиты LiteRouter · нет данных","LiteRouter limits · no data"):lines.toString();
        }
        chatLiteRouterQuota.setText(text);
        chatLiteRouterQuota.setContentDescription(text+" · "+lr("Подробнее о лимитах и восстановлении","Limit and recovery details"));
    }

    private void showChatLiteRouterQuotas(){
        if(!chatLiteRouterVisible()||!LiteRouterKeys.saved(this))return;
        boolean english="en".equals(java.util.Locale.getDefault().getLanguage());
        String model=chatModel(RouterProvider.LITEROUTER);
        ArrayList<String> slots=LiteRouterKeys.list(this);
        String slot=LiteRouterKeys.selected(this);
        StringBuilder details=new StringBuilder(LiteRouterKeys.displayName(LiteRouterKeys.name(this,slot),slot,slots.indexOf(slot),english));
        if(liteRouterSnapshot==null||!liteRouterScopeMatches())details.append("\n").append(lr("Нет данных","No data"));
        else{
            if(LiteRouterAccountPresentation.chatSnapshotStale(liteRouterSnapshot,liteRouterRefreshFailed,System.currentTimeMillis()))
                details.append("\n").append(lr("Данные устарели","Data is stale"));
            if(ui.chatBusy)details.append("\n").append(lr("Последний снимок до завершения работы","Last observed snapshot until work finishes"));
            long fetched=liteRouterSnapshot.optLong("fetched_at_ms",0);
            if(fetched>0)details.append("\n").append(lr("Обновлено: ","Updated: ")).append(java.text.DateFormat.getDateTimeInstance().format(new java.util.Date(fetched)));
            java.util.List<LiteRouterAccountPresentation.Quota> rows=LiteRouterAccountPresentation.compactQuotas(liteRouterSnapshot,model,english);
            if(rows.isEmpty())details.append("\n").append(lr("Нет данных о лимитах","No quota data"));
            for(LiteRouterAccountPresentation.Quota row:rows){
                details.append("\n\n").append(row.label).append("\n")
                    .append(lr("Использовано: ","Used: ")).append(row.used).append(" / ").append(row.limit)
                    .append(" · ").append(lr("Осталось: ","Remaining: ")).append(row.remaining);
                if(row.hasReset())details.append("\n").append(lr("Восстановление: ","Recovery: ")).append(row.reset);
            }
        }
        EvaDialogBuilder dialog=new EvaDialogBuilder().setTitle(lr("Лимиты LiteRouter","LiteRouter limits"))
            .setMessage(details.toString()).setNegativeButton(lr("Закрыть","Close"),null);
        if(!ui.chatBusy)dialog.setPositiveButton(lr("Обновить","Refresh"),(d,w)->{if(!ui.chatBusy&&liteRouterFetch!=null)liteRouterFetch.run();});
        dialog.show();
    }

    private void renderLiteRouterQuotas(LinearLayout parent,org.json.JSONObject snapshot){
        parent.removeAllViews();
        boolean english="en".equals(java.util.Locale.getDefault().getLanguage());
        String model=chatModel(RouterProvider.LITEROUTER);
        for(LiteRouterAccountPresentation.Quota row:LiteRouterAccountPresentation.compactQuotas(snapshot,model,english)){
            LinearLayout block=vertical();block.setPadding(dp(6),dp(7),dp(6),dp(7));parent.addView(block);
            block.addView(label(row.label,14,0xffdbeafe));
            block.addView(label(lr("Осталось","Remaining")+" · "+row.remaining+" / "+row.limit+
                "   "+lr("Использовано","Used")+" · "+row.used,13,0xffdbeafe));
            if(row.percent>=0){
                android.widget.ProgressBar bar=new android.widget.ProgressBar(this,null,android.R.attr.progressBarStyleHorizontal);
                bar.setMax(100);bar.setProgress(row.percent);
                bar.setProgressTintList(android.content.res.ColorStateList.valueOf(ACCENT));
                bar.setProgressBackgroundTintList(android.content.res.ColorStateList.valueOf(0xff303d50));
                bar.setContentDescription(row.label+" · "+row.percent+"%");
                block.addView(bar,new LinearLayout.LayoutParams(-1,dp(8)));
            }
            if(row.hasReset())block.addView(label(lr("Восстановление","Recovery")+" · "+row.reset,12,MUTED));
        }
    }

    private void buildLiteRouterAccount(LinearLayout parent){
        liteRouterAccountPanel=vertical();parent.addView(liteRouterAccountPanel);
        liteRouterAccountPanel.setVisibility(providerSelection.settings()==RouterProvider.LITEROUTER?View.VISIBLE:View.GONE);
        LinearLayout panel=liteRouterAccountPanel;
        panel.addView(label(lr("LiteRouter · Подключение","LiteRouter · Connection"),16,0xffdbeafe));
        TextView connectHint=label(lr("Войдите в официальный кабинет, создайте API-ключ и вставьте его сюда.","Sign in to the official dashboard, create an API key, then paste it here."),13,MUTED);panel.addView(connectHint);
        TextView status=label(lr("Нет данных","No data"),13,MUTED);panel.addView(status);
        panel.addView(label(lr("Активный ключ","Active key"),12,MUTED));
        Spinner keys=evaSpinner();panel.addView(keys);
        Button add=action(lr("Подключить LiteRouter","Connect LiteRouter"));panel.addView(add);
        stylePrimaryButton(add);
        final boolean[] filling={false};
        TextView summary=label("",15,0xffdbeafe);panel.addView(summary);
        LinearLayout quotas=vertical();panel.addView(quotas);
        Runnable render=()->{
            org.json.JSONObject snapshot=liteRouterSnapshot;
            if(snapshot==null){summary.setText("");quotas.removeAllViews();return;}
            summary.setText(LiteRouterAccountPresentation.compactSummary(snapshot,"en".equals(java.util.Locale.getDefault().getLanguage())));
            renderLiteRouterQuotas(quotas,snapshot);
        };
        Runnable fill=()->{
            ArrayList<String> slots=LiteRouterKeys.list(this);
            ArrayList<String> names=new ArrayList<>();
            for(int i=0;i<slots.size();i++)names.add(LiteRouterKeys.displayName(LiteRouterKeys.name(this,slots.get(i)),slots.get(i),i,"en".equals(java.util.Locale.getDefault().getLanguage())));
            if(names.isEmpty())names.add(lr("Нет сохранённых ключей","No saved keys"));
            connectHint.setVisibility(slots.isEmpty()?View.VISIBLE:View.GONE);
            add.setText(slots.isEmpty()?lr("Подключить LiteRouter","Connect LiteRouter"):lr("Добавить ключ","Add key"));
            filling[0]=true;
            keys.setAdapter(pickerAdapter(names));
            keys.setSelection(Math.max(0,slots.indexOf(LiteRouterKeys.selected(this))));
            filling[0]=false;
        };
        fill.run();
        LinearLayout actions=new LinearLayout(this);panel.addView(actions);
        Button refresh=action(lr("Обновить","Refresh"));actions.addView(refresh,new LinearLayout.LayoutParams(0,-2,1f));
        Button dashboard=action(lr("Личный кабинет","Account dashboard"));actions.addView(dashboard,new LinearLayout.LayoutParams(0,-2,1f));
        dashboard.setOnClickListener(v->{try{startActivity(new android.content.Intent(android.content.Intent.ACTION_VIEW,android.net.Uri.parse("https://literouter.com/api_dashboard.php")));}catch(Exception error){Toast.makeText(this,lr("Браузер недоступен","Browser unavailable"),Toast.LENGTH_SHORT).show();}});
        Runnable fetch=()->{
            if(!liteRouterScopeSlot.isEmpty()&&!liteRouterScopeMatches())clearLiteRouterSnapshot();
            if(liteRouterFetching)return;
            final int request=liteRouterAccountRequest.incrementAndGet();
            if(!LiteRouterKeys.saved(this)){clearLiteRouterSnapshot();render.run();refresh.setEnabled(true);status.setText(lr("Сначала сохраните ключ LiteRouter.","Save a LiteRouter key first."));return;}
            final String slot=LiteRouterKeys.selected(this);
            final String revision=LiteRouterKeys.revision(this,slot);
            liteRouterScopeSlot=slot;liteRouterScopeRevision=revision;
            liteRouterFetching=true;liteRouterFetchStarted=android.os.SystemClock.elapsedRealtime();
            render.run();renderChatLiteRouterQuota();
            status.setText(lr("Загрузка…","Loading…"));refresh.setEnabled(false);
            new Thread(()->{
                org.json.JSONObject snapshot=null;
                try{
                    String raw=NativeBridge.liteRouterAccount(LiteRouterKeys.load(this,slot));
                    if(raw!=null&&raw.startsWith("OK\n")){
                        snapshot=new org.json.JSONObject(raw.substring(3));
                        if(snapshot.optJSONObject("balance")==null)snapshot=null;
                    }
                    String code=snapshot==null&&raw!=null&&raw.startsWith("ERR\n")?raw.substring(4):snapshot==null?"":snapshot.optString("balance_error","");
                    int http=code.matches("http_[1-5][0-9]{2}")?Integer.parseInt(code.substring(5)):0;
                    DiagnosticLog.record(snapshot==null||snapshot.optBoolean("stale",false)?DiagnosticLog.Event.LITEROUTER_ACCOUNT_ERROR:DiagnosticLog.Event.LITEROUTER_ACCOUNT_OK,http);
                }catch(Exception error){DiagnosticLog.recordException(error);DiagnosticLog.record(DiagnosticLog.Event.LITEROUTER_ACCOUNT_ERROR,0);}
                final org.json.JSONObject captured=snapshot;
                runOnUiThread(()->{
                    if(isFinishing()||isDestroyed()||request!=liteRouterAccountRequest.get())return;
                    if(!LiteRouterKeys.currentRequest(request,liteRouterAccountRequest.get(),slot,revision,
                        LiteRouterKeys.selected(this),LiteRouterKeys.revision(this,slot))){
                        clearLiteRouterSnapshot();render.run();refresh.setEnabled(true);
                        status.setText(lr("Нет данных","No data"));return;
                    }
                    liteRouterFetching=false;liteRouterRefreshFailed=captured==null;
                    refresh.setEnabled(true);
                    if(captured!=null)liteRouterSnapshot=captured;
                    render.run();
                    renderChatLiteRouterQuota();
                    status.setText(captured==null?(liteRouterSnapshot==null?lr("Не удалось получить данные","Unable to fetch data"):lr("Данные устарели","Data is stale")):
                        (captured.optBoolean("stale",false)||LiteRouterAccountPresentation.hasBalanceError(captured))?lr("Данные устарели","Data is stale"):lr("Подключено","Connected"));
                });
            }).start();
        };
        liteRouterFetch=fetch;
        refresh.setOnClickListener(v->fetch.run());
        LinearLayout management=section(panel,lr("Управление ключами","Manage keys"),3);
        keys.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener(){
            @Override public void onItemSelected(AdapterView<?> p,View v,int position,long id){
                if(filling[0])return;
                ArrayList<String> slots=LiteRouterKeys.list(MainActivity.this);
                if(position>=0&&position<slots.size()&&!slots.get(position).equals(LiteRouterKeys.selected(MainActivity.this))){
                    if(providerInUse(RouterProvider.LITEROUTER)){
                        Toast.makeText(MainActivity.this,lr("Сначала завершите очередь LiteRouter","Finish the LiteRouter chat queue first"),Toast.LENGTH_SHORT).show();
                        fill.run();return;
                    }
                    LiteRouterKeys.select(MainActivity.this,slots.get(position));
                    providerKeySaved=ProviderSecret.isSaved(MainActivity.this,RouterProvider.LITEROUTER);
                    renderProviderKeyState();clearLiteRouterSnapshot();invalidateChatCatalog();fetch.run();
                }
            }
            @Override public void onNothingSelected(AdapterView<?> p){}
        });
        Button rename=action(lr("Изменить ключ","Edit key"));management.addView(rename);
        rename.setOnClickListener(v->{
            ArrayList<String> slots=LiteRouterKeys.list(this);
            int position=keys.getSelectedItemPosition();
            if(position<0||position>=slots.size()){Toast.makeText(this,lr("Нет сохранённых ключей","No saved keys"),Toast.LENGTH_SHORT).show();return;}
            String slot=slots.get(position);
            LinearLayout form=vertical();
            EditText input=new EditText(this);input.setSingleLine(true);input.setHint(lr("Название ключа","Key name"));
            input.setText(LiteRouterKeys.name(this,slot));input.setSelection(input.length());form.addView(input);
            EditText replacement=new EditText(this);replacement.setSingleLine(true);replacement.setInputType(129);replacement.setSaveEnabled(false);
            replacement.setHint(lr("Новый API-ключ (необязательно)","New API key (optional)"));form.addView(replacement);
            EvaDialog dialog=new EvaDialogBuilder().setTitle(lr("Изменить ключ LiteRouter","Edit LiteRouter key")).setView(form)
                .setNegativeButton(lr("Отмена","Cancel"),null).setPositiveButton(lr("Сохранить","Save"),null).create();
            dialog.setOnDismissListener(d->replacement.setText(""));
            dialog.setOnShowListener(d->dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).setOnClickListener(vv->{
                String name=LiteRouterKeys.normalizeName(input.getText().toString());
                if(name==null){input.setError(lr("Некорректное название ключа","Invalid key name"));return;}
                if(providerInUse(RouterProvider.LITEROUTER)&&replacement.length()>0){
                    replacement.setError(lr("Сначала завершите очередь LiteRouter","Finish the LiteRouter chat queue first"));return;
                }
                try{
                    if(!LiteRouterKeys.update(this,slot,name,replacement.getText().toString().trim()))throw new IllegalStateException();
                    fill.run();providerKeySaved=LiteRouterKeys.saved(this);renderProviderKeyState();clearLiteRouterSnapshot();invalidateChatCatalog();fetch.run();dialog.dismiss();
                }catch(Exception error){Toast.makeText(this,lr("Не удалось сохранить ключ","Unable to save key"),Toast.LENGTH_LONG).show();}
            }));
            dialog.show();
        });
        Button remove=action(lr("Удалить ключ","Remove key"));management.addView(remove);
        remove.setOnClickListener(v->{
            ArrayList<String> slots=LiteRouterKeys.list(this);
            int position=keys.getSelectedItemPosition();
            if(position<0||position>=slots.size()){Toast.makeText(this,"Нет сохранённых ключей",Toast.LENGTH_SHORT).show();return;}
            String slot=slots.get(position);
            new EvaDialogBuilder().setTitle(lr("Удалить ключ из Android Keystore?","Remove key from Android Keystore?")).setDangerousPositive()
                .setNegativeButton(lr("Отмена","Cancel"),null).setPositiveButton(lr("Удалить","Remove"),(d,w)->{
                    if(providerInUse(RouterProvider.LITEROUTER)){
                        Toast.makeText(this,lr("Сначала завершите очередь LiteRouter","Finish the LiteRouter chat queue first"),Toast.LENGTH_SHORT).show();return;
                    }
                    try{
                        if(LiteRouterKeys.remove(this,slot)){
                            LiteRouterKeys.select(this,LiteRouterKeys.selected(this));
                            providerKeySaved=ProviderSecret.isSaved(this,RouterProvider.LITEROUTER);
                            clearLiteRouterSnapshot();summary.setText("");quotas.removeAllViews();status.setText(lr("Сначала сохраните ключ LiteRouter.","Save a LiteRouter key first."));
                            fill.run();renderProviderKeyState();invalidateChatCatalog();
                            fetch.run();
                        }
                    }catch(Exception error){Toast.makeText(this,lr("Не удалось удалить ключ","Unable to remove key"),Toast.LENGTH_LONG).show();}
                }).show();
        });
        add.setOnClickListener(v->{
            LinearLayout form=vertical();
            form.addView(label(lr("Войдите в браузере и скопируйте API-ключ из официального кабинета.","Sign in in your browser and copy an API key from the official dashboard."),13,MUTED));
            Button login=action(lr("Войти в кабинет ключей","Sign in to key dashboard"));form.addView(login);
            login.setOnClickListener(w->{try{startActivity(new android.content.Intent(android.content.Intent.ACTION_VIEW,android.net.Uri.parse("https://literouter.com/api_dashboard_api_keys.php")));}catch(Exception error){Toast.makeText(this,lr("Браузер недоступен","Browser unavailable"),Toast.LENGTH_SHORT).show();}});
            EditText nameInput=new EditText(this);nameInput.setSingleLine(true);nameInput.setHint(lr("Название (например, Работа)","Name (e.g. Work)"));form.addView(nameInput);
            EditText keyInput=new EditText(this);keyInput.setSingleLine(true);keyInput.setInputType(129);keyInput.setSaveEnabled(false);keyInput.setHint("API-ключ");form.addView(keyInput);
            EvaDialog dialog=new EvaDialogBuilder().setTitle(lr("Новый ключ LiteRouter","New LiteRouter key")).setView(form)
                .setNegativeButton(lr("Отмена","Cancel"),null).setPositiveButton(lr("Сохранить","Save"),null).create();
            dialog.setOnDismissListener(d->keyInput.setText(""));
            dialog.setOnShowListener(d->dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).setOnClickListener(vv->{
                String name=LiteRouterKeys.normalizeName(nameInput.getText().toString());
                String value=keyInput.getText().toString().trim();
                if(name==null||name.isEmpty()){nameInput.setError(lr("Укажите название ключа","Enter a key name"));return;}
                if(value.isEmpty()){keyInput.setError(lr("Введите API-ключ","Enter API key"));return;}
                if(providerInUse(RouterProvider.LITEROUTER)){
                    keyInput.setError(lr("Сначала завершите очередь LiteRouter","Finish the LiteRouter chat queue first"));return;
                }
                try{
                    LiteRouterKeys.add(this,name,value);
                    fill.run();providerKeySaved=true;renderProviderKeyState();clearLiteRouterSnapshot();invalidateChatCatalog();fetch.run();dialog.dismiss();
                }catch(Exception error){Toast.makeText(this,lr("Не удалось сохранить ключ","Unable to save key"),Toast.LENGTH_LONG).show();}
            }));
            dialog.show();
        });
        styleSection(management);foldSection(management,false);
        styleSection(panel);
        liteRouterReload=()->{clearLiteRouterSnapshot();fill.run();render.run();refresh.setEnabled(true);fetch.run();};
        if(providerSelection.settings()==RouterProvider.LITEROUTER)fetch.run();
    }
    private void invalidateChatCatalog(){
        catalogRequests.keyChanged();modelCatalog.clear();routFreeModels.clear();visionModels.clear();visionCatalogProvider=null;modelCatalogLoaded=false;modelCatalogError="";
        refreshComposerOptions();
    }
    private void switchChatProvider(RouterProvider next){
        if(!providerSelection.selectChat(next))return;
        ui.provider=next;saveChatRoute();
        getPreferences(0).edit().putString("active_provider",next.id).apply();
        invalidateChatCatalog();
    }
    private void openProviderSettings(RouterProvider provider){
        switchSettingsProvider(provider);
        selectPage(4);
        if(currentPage==4&&providerSettingsBody!=null){
            providerSettingsBody.setVisibility(View.VISIBLE);
            if(providerSettingsSummary!=null)providerSettingsSummary.run();
            View title=((View)providerSettingsBody.getParent());
            title.post(()->{if(!isDestroyed()){android.graphics.Rect rect=new android.graphics.Rect(0,0,title.getWidth(),dp(64));title.requestRectangleOnScreen(rect,false);}});
        }
    }
    private void loadModelCatalog(){
        if(!chatProviderKeySaved()||catalogRequests.busy())return;
        final RouterProvider route=providerSelection.chat();final int request=catalogRequests.begin();
        modelCatalogError="";refreshComposerOptions();
        new Thread(()->{
            try{
                String key=ProviderSecret.load(this,route);
                if(key.isEmpty())throw new IOException("Сначала сохраните API-ключ.");
                String response=NativeBridge.modelCatalog(route.id,key);
                if(response==null||!response.startsWith("OK\n"))
                    throw new IOException(response!=null&&response.startsWith("ERR\n")?response.substring(4):"Каталог недоступен.");
                JSONArray data=new JSONArray(response.substring(3));
                ArrayList<String> result=new ArrayList<>();HashSet<String> free=new HashSet<>(),vision=new HashSet<>();
                for(int i=0;i<data.length();i++){
                    JSONObject item=data.getJSONObject(i);String id=item.getString("id");result.add(id);
                    if(item.optBoolean("free_hint"))free.add(id);
                    JSONObject input=item.optJSONObject("image_input");
                    if(input!=null&&"supported".equals(input.optString("state")))vision.add(id);
                }
                runOnUiThread(()->{if(isFinishing()||isDestroyed()||!catalogRequests.isCurrent(request))return;modelCatalog.clear();modelCatalog.addAll(result);routFreeModels.clear();routFreeModels.addAll(free);visionModels.clear();visionModels.addAll(vision);visionCatalogProvider=route;modelCatalogLoaded=true;modelCatalogError="";refreshComposerOptions();});
            }catch(Exception e){
                String message=e instanceof IOException?e.getMessage():"Не удалось прочитать ответ провайдера.";
                runOnUiThread(()->{if(!isFinishing()&&!isDestroyed()&&catalogRequests.isCurrent(request)){modelCatalogError=message==null?"Не удалось загрузить модели.":message;refreshComposerOptions();}});
            }finally{
                runOnUiThread(()->{
                    boolean reload=catalogRequests.finish();
                    if(isFinishing()||isDestroyed())return;
                    if(reload&&chatProviderKeySaved()&&openMenu==ComposerMenu.MODEL)loadModelCatalog();
                    refreshComposerOptions();
                });
            }
        }).start();
    }
    // Glass surfaces are painted directly; no costly live blur or bitmap overlays.
    private GradientDrawable gradient(int[] colors,int stroke,int radius){
        GradientDrawable d=new GradientDrawable(GradientDrawable.Orientation.TL_BR,colors);
        d.setCornerRadius(dp(radius));d.setStroke(dp(1),stroke);return d;
    }
    private GradientDrawable glass(){return gradient(new int[]{0xe6251e30,0xe61a1725},BORDER_SOFT,PANEL_RADIUS);}
    private GradientDrawable compactGlass(){return rounded(0xd9251e30,BORDER_SOFT,ROW_RADIUS);}
    private GradientDrawable accent(){return gradient(new int[]{ACCENT,0xff5ea8ff},0x00000000,CONTROL_RADIUS);}
    private GradientDrawable primaryNavigation(boolean selected){return selected?rounded(ACCENT_SOFT,BORDER_SOFT,ROW_RADIUS):null;}
    private final class WorkspaceBackground extends android.graphics.drawable.Drawable {
        private final android.graphics.Paint paint=new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
        private android.graphics.Shader upper,lower;
        @Override protected void onBoundsChange(android.graphics.Rect b){
            super.onBoundsChange(b);
            float w=b.width(),h=b.height();if(w<=0||h<=0)return;
            upper=new android.graphics.RadialGradient(w*.93f,h*.12f,Math.max(w,h)*.57f,new int[]{0x408d82e8,0x008d82e8},null,android.graphics.Shader.TileMode.CLAMP);
            lower=new android.graphics.RadialGradient(w*.12f,h*.89f,Math.max(w,h)*.53f,new int[]{0x249486f2,0x009486f2},null,android.graphics.Shader.TileMode.CLAMP);
        }
        @Override public void draw(android.graphics.Canvas c){
            android.graphics.Rect b=getBounds();if(b.isEmpty())return;
            c.save();c.translate(b.left,b.top);paint.setStyle(android.graphics.Paint.Style.FILL);paint.setShader(null);paint.setColor(CANVAS);c.drawRect(0,0,b.width(),b.height(),paint);
            if(upper!=null&&lower!=null){paint.setShader(upper);c.drawRect(0,0,b.width(),b.height(),paint);paint.setShader(lower);c.drawRect(0,0,b.width(),b.height(),paint);}
            paint.setShader(null);c.restore();
        }
        @Override public void setAlpha(int alpha){}
        @Override public void setColorFilter(android.graphics.ColorFilter filter){}
        @Override public int getOpacity(){return android.graphics.PixelFormat.OPAQUE;}
    }
    private Spinner evaSpinner(){
        Spinner spinner=new Spinner(this,Spinner.MODE_DROPDOWN);styleSpinner(spinner);return spinner;
    }
    private void styleSpinner(Spinner spinner){
        spinner.setMinimumHeight(dp(TOUCH_SIZE));spinner.setPadding(dp(12),0,dp(12),0);
        spinner.setBackgroundTintList(android.content.res.ColorStateList.valueOf(MUTED));
        spinner.setPopupBackgroundDrawable(dialogSurface());
    }
    private ArrayAdapter<String> pickerAdapter(List<String> values){
        return new ArrayAdapter<String>(this,android.R.layout.simple_spinner_item,values){
            @Override public View getView(int position,View convertView,android.view.ViewGroup parent){
                TextView t=(TextView)super.getView(position,convertView,parent);t.setTextColor(TEXT);t.setTextSize(14);t.setSingleLine(true);t.setEllipsize(android.text.TextUtils.TruncateAt.END);return t;
            }
            @Override public View getDropDownView(int position,View convertView,android.view.ViewGroup parent){
                TextView t=(TextView)super.getDropDownView(position,convertView,parent);t.setTextColor(TEXT);t.setTextSize(14);t.setSingleLine(false);t.setMinHeight(dp(48));t.setPadding(dp(14),dp(8),dp(14),dp(8));return t;
            }
        };
    }
    private TextView label(String value,int size,int color){TextView t=new TextView(this);t.setText(value);t.setTextSize(size);t.setTextColor(color);return t;}
    private LinearLayout vertical(){LinearLayout view=new LinearLayout(this);view.setOrientation(LinearLayout.VERTICAL);return view;}
    private Button action(String title){Button button=new Button(this);button.setText(title);styleChatButton(button);return button;}
    private ChatDrafts chatDrafts;
    private ChatDrafts replyDrafts;
    private ChatPendingDrafts pendingDrafts;
    private void rememberDraft(){
        // The hidden composer may belong to a different or previously selected chat.
        if(chatPane.getVisibility()==View.VISIBLE&&!catalog.scheduledChat(catalog.chatId()))chatDrafts.put(catalog.chatId(),composer.getText().toString());
    }
    private void activateRuntime(){
        String id=catalog.chatId();
        if(ui.id.equals(id))return;
        closeActivityJournal();closeComposerMenu();
        if(messageScroll!=null){ui.scrollY=messageScroll.getScrollY();messageScroll.removeAllViews();}
        ui=runtimeFor(id);
        if(!catalog.scheduledChat(id)){if(providerSelection.selectChat(ui.provider))invalidateChatCatalog();else refreshComposerOptions();}
        if(messageScroll!=null){
            messageScroll.addView(ui.messages);
            final ChatRuntime selected=ui;
            messageScroll.post(()->{if(ui==selected)messageScroll.scrollTo(0,selected.scrollY);});
        }
        if(evaCompanion!=null)evaCompanion.setCompanionState(ui.companionMood);
        updateQueueUi(ui);updateExportAvailability();refreshJournalBubble();
        pruneIdleChatViews();
    }
    private void pruneIdleChatViews(){
        int idle=0;
        for(ChatRuntime run:chats.values())if(run!=ui&&!run.working())idle++;
        if(idle<=8)return;
        java.util.Iterator<java.util.Map.Entry<String,ChatRuntime>> iterator=chats.entrySet().iterator();
        while(idle>8&&iterator.hasNext()){
            ChatRuntime candidate=iterator.next().getValue();
            if(candidate==ui||candidate.working())continue;
            dispatchSlots.cancelWaiting(candidate.id);iterator.remove();idle--;
        }
    }
    private void restoreDraft(){activateRuntime();composer.setText(chatDrafts.get(catalog.chatId()));composer.setSelection(composer.length());refreshReplyBanner();refreshAttachmentDraft();}
    private final android.util.SparseArray<android.graphics.Bitmap> sceneArt=new android.util.SparseArray<>();
    private SceneSurface scene(int resource,boolean banner,int edge){
        android.graphics.Bitmap bitmap=sceneArt.get(resource);
        if(bitmap==null){
            bitmap=android.graphics.BitmapFactory.decodeResource(getResources(),resource);
            sceneArt.put(resource,bitmap);
        }
        return new SceneSurface(bitmap,dp(banner?18:14),edge,banner);
    }
    private Button shortcut(LinearLayout row,String title,int kind,View.OnClickListener click){
        Button button=action(title);
        button.setStateListAnimator(null);
        button.setMinimumWidth(0);button.setMinWidth(0);
        button.setMinHeight(dp(TOUCH_SIZE));button.setTextSize(13);
        button.setGravity(Gravity.CENTER);
        button.setPadding(dp(10),dp(4),dp(10),dp(4));
        button.setCompoundDrawablesWithIntrinsicBounds(new NavIcon(kind),null,null,null);
        button.setCompoundDrawablePadding(dp(4));
        button.setBackground(new android.graphics.drawable.RippleDrawable(
            android.content.res.ColorStateList.valueOf(0x24ffffff),
            rounded(0x0ff1f5ff,BORDER_SOFT,CONTROL_RADIUS),null));
        button.setOnClickListener(click);
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(0,dp(TOUCH_SIZE),1);
        if(row.getChildCount()>0)lp.leftMargin=dp(6);
        row.addView(button,lp);
        return button;
    }
    private TextView evaScreen(){
        LinearLayout page=vertical();screens.add(page);pages.addView(page,new LinearLayout.LayoutParams(-1,-1));
        homeScroll=new ScrollView(this);homeScroll.setFillViewport(true);homeScroll.setVerticalScrollBarEnabled(false);
        homeScroll.setFocusableInTouchMode(true);page.addView(homeScroll,new LinearLayout.LayoutParams(-1,-1));
        LinearLayout home=vertical();home.setPadding(0,0,0,dp(8));homeScroll.addView(home);
        LinearLayout hero=vertical();
        hero.setPadding(dp(6),dp(4),dp(2),dp(4));home.addView(hero);
        LinearLayout identityRow=new LinearLayout(this);identityRow.setGravity(Gravity.CENTER_VERTICAL);hero.addView(identityRow);
        ImageView emblem=new ImageView(this);emblem.setImageResource(R.drawable.icon_foreground);
        emblem.setScaleType(ImageView.ScaleType.FIT_CENTER);emblem.setContentDescription("Логотип Евы");
        emblem.setPadding(dp(1),dp(1),dp(1),dp(1));
        identityRow.addView(emblem,new LinearLayout.LayoutParams(dp(36),dp(36)));
        LinearLayout identity=vertical();identity.setPadding(dp(8),0,0,0);identityRow.addView(identity,new LinearLayout.LayoutParams(0,-2,1));
        identity.addView(heading("EvoHime",20));
        TextView state=label("",12,0xffd9b397);state.setVisibility(View.GONE);identity.addView(state);
        Button search=homeIcon("","Поиск проектов и чатов");identityRow.addView(search,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        LinearLayout shortcuts=new LinearLayout(this);
        shortcuts.setPadding(0,dp(8),0,dp(4));
        home.addView(shortcuts);
        search.setPadding(dp(13),dp(13),dp(13),dp(13));
        search.setForeground(new NavIcon(13));
        search.setForegroundGravity(Gravity.CENTER);
        search.setBackground(rounded(ACCENT_SOFT,BORDER_SOFT,CONTROL_RADIUS));
        Button task=shortcut(shortcuts,companionText("Новая задача","New task"),18,v->{
            openTab(MobileNavigation.TASKS);
            if(currentPage==MobileNavigation.TASKS)createHiveSchedule();
        });
        task.setContentDescription("Создать задачу");
        Button projectShortcut=shortcut(shortcuts,companionText("Новый проект","New project"),5,v->{
            if(!anyChatWork()&&!githubAccountBusy)showNewProjectDialog();
        });
        projectShortcut.setContentDescription("Создать проект");
        homeActions.add(projectShortcut);
        updateBanner=new LinearLayout(this);updateBanner.setGravity(Gravity.CENTER_VERTICAL);
        updateBanner.setPadding(dp(10),dp(4),dp(4),dp(4));updateBanner.setBackground(rounded(0x50334f70,0xff548caa,CONTROL_RADIUS));
        LinearLayout.LayoutParams updateLp=new LinearLayout.LayoutParams(-1,-2);updateLp.topMargin=dp(8);home.addView(updateBanner,updateLp);
        TextView updateIcon=label("↑",24,ACCENT);updateBanner.addView(updateIcon,new LinearLayout.LayoutParams(dp(32),-2));
        updateBannerText=label("",13,TEXT);updateBanner.addView(updateBannerText,new LinearLayout.LayoutParams(0,-2,1));
        updateBannerAction=action("Обновить");stylePrimaryButton(updateBannerAction);updateBanner.addView(updateBannerAction);
        updateBannerAction.setOnClickListener(v->{if(ui.githubReview){openUpdates();return;}openUpdates();updatePrimaryAction();});
        Button hideUpdate=iconAction("×","Скрыть плашку обновления");updateBanner.addView(hideUpdate,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        hideUpdate.setOnClickListener(v->{if(asset!=null)dismissedUpdate=asset.version;renderUpdate();});
        updateBanner.setVisibility(View.GONE);
        homeSearch=new EditText(this);homeSearch.setSingleLine(true);homeSearch.setTextSize(14);homeSearch.setHint("Поиск проектов и чатов");homeSearch.setContentDescription("Поиск проектов и чатов");styleField(homeSearch);homeSearch.setVisibility(View.GONE);home.addView(homeSearch);
        search.setOnClickListener(v->{
            if(homeSearch.getVisibility()==View.VISIBLE){
                closeHomeSearch();
            }else{
                homeSearch.setVisibility(View.VISIBLE);homeSearch.requestFocus();
                android.view.inputmethod.InputMethodManager keyboard=(android.view.inputmethod.InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
                if(keyboard!=null)keyboard.showSoftInput(homeSearch,android.view.inputmethod.InputMethodManager.SHOW_IMPLICIT);
            }
        });
        homeSearch.addTextChangedListener(new TextWatcher(){
            @Override public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            @Override public void onTextChanged(CharSequence s,int start,int before,int count){renderHome();}
            @Override public void afterTextChanged(Editable s){}
        });
        LinearLayout header=new LinearLayout(this);header.setGravity(android.view.Gravity.CENTER_VERTICAL);header.setPadding(0,dp(8),0,dp(2));
        header.addView(heading("Проекты и чаты",18),new LinearLayout.LayoutParams(0,-2,1));
        Button expand=action("Все чаты");
        styleHomeRow(expand);expand.setTextSize(13);
        expand.setOnClickListener(v->{
            for(ChatCatalog.Item project:catalog.projects())expandedProjects.add(project.id);
            persistHomeExpansion();closeHomeSearch();renderHome();
            homeScroll.post(()->homeScroll.smoothScrollTo(0,header.getTop()));
        });
        header.addView(expand);home.addView(header);
        homeHeaderActionCount=homeActions.size();
        homeBusyState=label("Ева завершает текущий запрос…",12,MUTED);homeBusyState.setPadding(dp(6),0,dp(6),dp(10));
        home.addView(homeBusyState);
        homeProjects=vertical();home.addView(homeProjects);
        homeRecent=vertical();homeRecent.setPadding(0,dp(12),0,0);home.addView(homeRecent);
        chatPane=vertical();chatPane.setFocusableInTouchMode(true);chatPane.setDescendantFocusability(android.view.ViewGroup.FOCUS_BEFORE_DESCENDANTS);chatPane.setVisibility(View.GONE);
        LinearLayout.LayoutParams chatParams=new LinearLayout.LayoutParams(-1,-1);chatParams.gravity=Gravity.CENTER_HORIZONTAL;
        page.addView(chatPane,chatParams);
        page.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or,ob)->{
            int available=page.getWidth()-page.getPaddingLeft()-page.getPaddingRight();
            if(available<=0)return;
            int width=Math.min(available,dp(ChatSurfacePresentation.MAX_CHAT_WIDTH_DP));
            if(chatParams.width!=width){chatParams.width=width;chatPane.setLayoutParams(chatParams);}
        });
        LinearLayout chatHeader=new LinearLayout(this);chatHeader.setGravity(android.view.Gravity.CENTER_VERTICAL);chatHeader.setPadding(0,dp(2),0,dp(4));
        Button back=iconAction("‹","К проектам и чатам");chatHeader.addView(back,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        ImageView chatAvatar=new ImageView(this);chatAvatar.setImageResource(R.drawable.icon_foreground);
        chatAvatar.setScaleType(ImageView.ScaleType.FIT_CENTER);chatAvatar.setPadding(dp(5),dp(5),dp(5),dp(5));
        chatAvatar.setBackground(rounded(ACCENT_SOFT,BORDER,CONTROL_RADIUS));
        chatAvatar.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        chatHeader.addView(chatAvatar,new LinearLayout.LayoutParams(dp(36),dp(36)));
        LinearLayout titles=vertical();titles.setPadding(dp(SPACE),0,dp(SPACE),0);projectTitle=label("",12,0xffa9bfd8);
        projectTitle.setSingleLine(true);projectTitle.setEllipsize(android.text.TextUtils.TruncateAt.END);
        chatTitle=heading("",18);chatTitle.setMaxLines(1);chatTitle.setEllipsize(android.text.TextUtils.TruncateAt.END);
        titles.addView(chatTitle);titles.addView(projectTitle);chatHeader.addView(titles,new LinearLayout.LayoutParams(0,-2,1));
        chatExport=new ImageButton(this);chatExport.setImageDrawable(new NavIcon(17));
        chatExport.setScaleType(ImageView.ScaleType.CENTER);chatExport.setPadding(0,0,0,0);
        chatExport.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x24ffffff),
            rounded(0x0ff1f5ff,BORDER_SOFT,CONTROL_RADIUS),null));
        chatExport.setContentDescription("Экспорт чата");chatExport.setTooltipText("Экспорт чата");
        chatExport.setEnabled(false);chatExport.setAlpha(.45f);
        chatHeader.addView(chatExport,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        chatExport.setOnClickListener(v->beginChatExport());
        Button chatActions=iconAction("⋮","Действия чата");chatHeader.addView(chatActions,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        chatActions.setOnClickListener(v->{
            EvaPopupMenu menu=new EvaPopupMenu(chatActions);
            menu.getMenu().add(0,1,0,"Обновить историю").setEnabled(!ui.chatBusy&&ui.sendQueue.isEmpty());
            menu.getMenu().add(0,2,2,companionText("Журнал последней задачи","Last task activity")).setEnabled(ui.lastJournal!=null);
            menu.getMenu().add(0,3,4,"Уведомления Евы");
            menu.setOnMenuItemClickListener(item->{
                if(item.getItemId()==1){if(!ui.chatBusy&&ui.sendQueue.isEmpty())refreshChat();return true;}
                if(item.getItemId()==2){showActivityJournal(ui.lastJournal);return true;}
                if(item.getItemId()==3){requestTaskNotices(true);return true;}
                return false;
            });
            menu.show();
        });
        LinearLayout.LayoutParams headerParams=new LinearLayout.LayoutParams(-1,-2);headerParams.bottomMargin=dp(4);chatPane.addView(chatHeader,headerParams);
        back.setOnClickListener(v->{if(openMenu!=ComposerMenu.NONE){closeComposerMenu();return;}showHome();});
        chatBody=new FrameLayout(this);
        chatPane.addView(chatBody,new LinearLayout.LayoutParams(-1,0,1));
        messageScroll=new ScrollView(this);messageScroll.setFillViewport(true);messageScroll.setVerticalScrollBarEnabled(false);messageScroll.addView(ui.messages);
        chatBody.addView(messageScroll,new FrameLayout.LayoutParams(-1,-1));
        jumpToLatest=iconAction("↓","К последнему сообщению");
        jumpToLatest.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x33ffffff),accent(),null));
        jumpToLatest.setElevation(dp(3));jumpToLatest.setVisibility(View.GONE);
        FrameLayout.LayoutParams jumpParams=new FrameLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE),Gravity.BOTTOM|Gravity.END);
        jumpParams.bottomMargin=dp(8);jumpParams.setMarginEnd(dp(8));chatBody.addView(jumpToLatest,jumpParams);
        jumpToLatest.setOnClickListener(v->scrollToLatest());
        messageScroll.setOnScrollChangeListener((v,x,y,oldX,oldY)->refreshJumpToLatest());
        messageScroll.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or,ob)->refreshJumpToLatest());
        composerMenuPanel=vertical();composerMenuPanel.setPadding(dp(SPACE),dp(SMALL_SPACE),dp(SPACE),dp(SPACE));
        composerMenuPanel.setBackground(rounded(SURFACE,BORDER,PANEL_RADIUS));
        composerMenuPanel.setClipToOutline(true);
        composerMenuPanel.setElevation(dp(4));composerMenuPanel.setVisibility(View.GONE);
        composerMenuPanel.setClickable(true);composerMenuPanel.setFocusableInTouchMode(true);
        FrameLayout.LayoutParams menuParams=new FrameLayout.LayoutParams(-1,dp(320),android.view.Gravity.BOTTOM);
        menuParams.bottomMargin=dp(SMALL_SPACE);chatBody.addView(composerMenuPanel,menuParams);
        chatBody.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or,ob)->resizeComposerMenu());
        LinearLayout queueStatusRow=vertical();
        chatStatus=label("",12,MUTED);chatStatus.setPadding(0,dp(4),dp(6),dp(4));queueStatusRow.addView(chatStatus,new LinearLayout.LayoutParams(-1,-2));
        LinearLayout queueActions=new LinearLayout(this);queueStatusRow.addView(queueActions);
        retryQueue=action("Повторить запрос");stylePrimaryButton(retryQueue);retryQueue.setVisibility(View.GONE);
        retryQueue.setOnClickListener(v->{if(ui.sendQueue.isPaused()){ui.sendQueue.resume();startNextMessage();}});
        queueActions.addView(retryQueue,new LinearLayout.LayoutParams(0,-2,1));
        cancelQueue=action("Отменить очередь");cancelQueue.setVisibility(View.GONE);
        queueActions.addView(cancelQueue,new LinearLayout.LayoutParams(0,-2,1));cancelQueue.setOnClickListener(v->confirmCancelQueue());chatPane.addView(queueStatusRow);
        LinearLayout composerPanel=vertical();
        composerControls=vertical();
        scheduledReadOnlyHint=label(lr("Чат автономной задачи · только просмотр. До 40 последних сообщений; более ранние доступны в экспорте чата.","Scheduled task chat · read-only. Up to 40 recent messages; older messages are available in chat export."),13,MUTED);
        scheduledReadOnlyHint.setPadding(dp(8),dp(8),dp(8),dp(8));scheduledReadOnlyHint.setVisibility(View.GONE);
        // Non-modal journal is a measured part of the composer, directly above Eva.
        journalBox=vertical();journalBox.setPadding(dp(6),dp(2),dp(6),dp(4));
        journalBox.setBackground(rounded(SURFACE,BORDER_SOFT,ROW_RADIUS));journalBox.setVisibility(View.GONE);
        LinearLayout journalHeader=new LinearLayout(this);journalHeader.setGravity(Gravity.CENTER_VERTICAL);
        TextView journalTitle=label(companionText("Ход выполнения","Task activity"),13,TEXT);
        journalTitle.setAccessibilityHeading(true);
        journalHeader.addView(journalTitle,new LinearLayout.LayoutParams(0,-2,1));
        Button closeJournal=iconAction("×",companionText("Свернуть журнал","Collapse activity"));
        closeJournal.setOnClickListener(v->closeActivityJournal());
        journalHeader.addView(closeJournal,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        journalBox.addView(journalHeader,new LinearLayout.LayoutParams(-1,-2));
        journalScroll=new ScrollView(this){
            @Override protected void onMeasure(int widthSpec,int heightSpec){
                float density=getResources().getDisplayMetrics().density;
                int available=chatPane!=null&&chatPane.getHeight()>0?Math.round(chatPane.getHeight()/density):getResources().getConfiguration().screenHeightDp;
                int cap=dp(ChatSurfacePresentation.journalMaxHeightDp(available));
                int requested=View.MeasureSpec.getMode(heightSpec)==View.MeasureSpec.UNSPECIFIED?cap:Math.min(cap,View.MeasureSpec.getSize(heightSpec));
                super.onMeasure(widthSpec,View.MeasureSpec.makeMeasureSpec(requested,View.MeasureSpec.AT_MOST));
            }
        };
        journalScroll.setFillViewport(false);journalBox.addView(journalScroll,new LinearLayout.LayoutParams(-1,-2));
        LinearLayout.LayoutParams journalParams=new LinearLayout.LayoutParams(-1,-2);journalParams.bottomMargin=dp(SMALL_SPACE);
        composerPanel.addView(journalBox,journalParams);
        composerPanel.addView(scheduledReadOnlyHint);composerPanel.addView(composerControls);
        // Sibling above the input, never a competing child of the editable row.
        companionStage=new LinearLayout(this);companionStage.setGravity(Gravity.START|Gravity.BOTTOM);
        companionStage.setVisibility(View.GONE);composerControls.addView(companionStage,new LinearLayout.LayoutParams(-1,-2));
        evaCompanion=new EvaCompanionView(this);companionStage.addView(evaCompanion,new LinearLayout.LayoutParams(dp(48),dp(56)));
        // One persistent, tappable status while busy; details live in the existing journal.
        companionSpeech=label("",12,TEXT);companionSpeech.setMaxLines(2);
        companionSpeech.setEllipsize(android.text.TextUtils.TruncateAt.END);
        companionSpeech.setPadding(dp(10),dp(5),dp(10),dp(5));companionSpeech.setMinHeight(dp(44));
        companionSpeech.setGravity(Gravity.CENTER_VERTICAL);companionSpeech.setFocusable(true);
        companionSpeech.setBackground(new android.graphics.drawable.RippleDrawable(
            android.content.res.ColorStateList.valueOf(0x24ffffff),rounded(ACCENT_SOFT,BORDER_SOFT,ROW_RADIUS),null));
        LinearLayout.LayoutParams speechParams=new LinearLayout.LayoutParams(-2,-2);
        speechParams.gravity=Gravity.CENTER_VERTICAL;speechParams.setMarginStart(dp(4));
        companionStage.addView(companionSpeech,speechParams);companionSpeech.setVisibility(View.GONE);
        companionSpeech.setOnClickListener(v->showActivityJournal(ui.activeJournal));
        chatPane.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or,ob)->{if(r-l!=or-ol||b-t!=ob-ot)applyCompanionSettings();});
        LinearLayout optionGroup=vertical();
        LinearLayout optionsSecond=new LinearLayout(this);optionsSecond.setGravity(Gravity.CENTER_VERTICAL);optionsSecond.setVisibility(View.GONE);
        LinearLayout options=new LinearLayout(this);options.setGravity(android.view.Gravity.CENTER_VERTICAL);
        composerProvider=composerOption(options,1.05f);composerModel=composerOption(options,1.90f);composerEffort=composerOption(options,1.10f);
        composerProvider.setOnClickListener(v->chooseComposerProvider());
        composerModel.setOnClickListener(v->chooseComposerModel());
        composerEffort.setOnClickListener(v->chooseComposerEffort());
        optionGroup.addView(options,new LinearLayout.LayoutParams(-1,-2));
        optionGroup.addView(optionsSecond,new LinearLayout.LayoutParams(-1,-2));
        composerControls.addView(optionGroup,new LinearLayout.LayoutParams(-1,-2));
        chatLiteRouterQuota=label("",11,MUTED);chatLiteRouterQuota.setMaxLines(2);
        chatLiteRouterQuota.setEllipsize(android.text.TextUtils.TruncateAt.END);
        chatLiteRouterQuota.setPadding(dp(8),dp(2),dp(8),dp(2));
        chatLiteRouterQuota.setFocusable(true);chatLiteRouterQuota.setVisibility(View.GONE);
        composerControls.addView(chatLiteRouterQuota,new LinearLayout.LayoutParams(-1,-2));
        chatLiteRouterQuota.setOnClickListener(v->showChatLiteRouterQuotas());
        optionGroup.addOnLayoutChangeListener((v,l,t,r,b,ol,ot,or,ob)->{
            if(r<=l)return;
            int widthDp=Math.round((r-l)/getResources().getDisplayMetrics().density);
            boolean stacked=ChatSurfacePresentation.stackModelOptions(widthDp,getResources().getConfiguration().fontScale);
            if(stacked==(optionsSecond.getVisibility()==View.VISIBLE))return;
            options.removeAllViews();optionsSecond.removeAllViews();
            addComposerOption(options,composerProvider,1.05f);
            if(!stacked)addComposerOption(options,composerModel,1.90f);
            addComposerOption(options,composerEffort,1.10f);
            if(stacked)addComposerOption(optionsSecond,composerModel,1f);
            optionsSecond.setVisibility(stacked?View.VISIBLE:View.GONE);
        });
        replyBanner=new LinearLayout(this);replyBanner.setGravity(Gravity.CENTER_VERTICAL);
        replyBanner.setPadding(dp(10),dp(4),dp(4),dp(4));replyBanner.setBackground(rounded(ACCENT_SOFT,BORDER_SOFT,CONTROL_RADIUS));
        replyBannerText=label("",13,TEXT);replyBannerText.setMaxLines(2);replyBannerText.setEllipsize(android.text.TextUtils.TruncateAt.END);
        replyBanner.addView(replyBannerText,new LinearLayout.LayoutParams(0,-2,1));
        Button dismissReply=iconAction("×",companionText("Убрать цитату","Remove reply quote"));
        replyBanner.addView(dismissReply,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        dismissReply.setOnClickListener(v->{replyDrafts.put(catalog.chatId(),"");refreshReplyBanner();});
        composerControls.addView(replyBanner,new LinearLayout.LayoutParams(-1,-2));replyBanner.setVisibility(View.GONE);
        attachmentScroll=new HorizontalScrollView(this);attachmentScroll.setHorizontalScrollBarEnabled(false);attachmentScroll.setFillViewport(false);
        attachmentRows=new LinearLayout(this);attachmentRows.setGravity(Gravity.CENTER_VERTICAL);
        attachmentScroll.addView(attachmentRows,new android.widget.FrameLayout.LayoutParams(-2,-2));
        attachmentScroll.setVisibility(View.GONE);composerControls.addView(attachmentScroll,new LinearLayout.LayoutParams(-1,-2));
        LinearLayout row=new LinearLayout(this);row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(4),dp(4),dp(4),dp(4));
        row.setBackground(rounded(SURFACE,BORDER,18));
        LinearLayout.LayoutParams inputRowParams=new LinearLayout.LayoutParams(-1,-2);inputRowParams.topMargin=dp(6);
        composerControls.addView(row,inputRowParams);chatPane.addView(composerPanel);
        applyCompanionSettings();
        composerAccess=new ImageButton(this);composerAccess.setScaleType(ImageView.ScaleType.CENTER);composerAccess.setPadding(0,0,0,0);
        LinearLayout.LayoutParams accessParams=new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE));accessParams.rightMargin=dp(SMALL_SPACE);
        row.addView(composerAccess,accessParams);composerAccess.setOnClickListener(v->chooseComposerAccess());
        attachmentButton=iconAction("📎",companionText("Прикрепить текстовый файл","Attach a text file"));
        attachmentButton.setTooltipText(companionText("Текстовые файлы, код, JSON, CSV, Markdown","Text files, code, JSON, CSV, Markdown"));
        row.addView(attachmentButton,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        attachmentButton.setOnClickListener(v->showAttachmentChoices());
        composer=new EditText(this);composer.setHint("Сообщение Еве");composer.setMaxLines(5);composer.setInputType(android.text.InputType.TYPE_CLASS_TEXT|android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE);composer.setImeOptions(android.view.inputmethod.EditorInfo.IME_ACTION_SEND);styleField(composer);
        composer.setBackground(null);composer.setMinHeight(dp(TOUCH_SIZE));
        composer.setPadding(dp(12),dp(10),dp(12),dp(10));
        composer.setSaveEnabled(false);
        composer.setOnFocusChangeListener((v,focused)->{if(focused&&openMenu!=ComposerMenu.NONE)closeComposerMenu();});
        row.addView(composer,new LinearLayout.LayoutParams(0,-2,1));send=action("↑");sendShowsStop=false;stylePrimaryButton(send);send.setStateListAnimator(null);send.setElevation(0);send.setTextSize(24);send.setMinWidth(0);send.setMinimumWidth(0);send.setPadding(0,0,0,0);send.setContentDescription("Отправить сообщение");LinearLayout.LayoutParams sendParams=new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE));sendParams.leftMargin=dp(SMALL_SPACE);row.addView(send,sendParams);refreshComposerOptions();
        send.setEnabled(false);send.setOnClickListener(v->{
            if(!showStop()){submitChat();return;}
            if(!ui.stopRequested){
                ui.stopRequested=NativeBridge.stopTurn(ui.activeTurn.chatId,ui.activeTurn.turnId);
                if(!ui.stopRequested)Toast.makeText(this,"Задача уже завершается",Toast.LENGTH_SHORT).show();
                updateSendAvailability();
            }
        });
        chatStatus.setOnClickListener(v->{if(ui.sendQueue.isPaused()){ui.sendQueue.resume();startNextMessage();}else if(!ui.historyReady&&!ui.chatBusy)refreshChat(catalog.scheduledChat(ui.id));});
        composer.addTextChangedListener(new TextWatcher(){
            @Override public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            @Override public void onTextChanged(CharSequence s,int start,int before,int count){updateSendAvailability();}
            @Override public void afterTextChanged(Editable s){rememberDraft();}
        });
        composer.setOnEditorActionListener((view,id,event)->{if(id==android.view.inputmethod.EditorInfo.IME_ACTION_SEND){submitChat();return true;}return false;});
        refreshAttachmentDraft();renderHome();return state;
    }
    private void updateChatChrome(){
        if(appHeading!=null)appHeading.setVisibility(View.GONE);
        if(appSubtitle!=null)appSubtitle.setVisibility(View.GONE);
        if(mainNavigation!=null)mainNavigation.setVisibility(currentPage==0&&imeVisible?View.GONE:View.VISIBLE);
        boolean readOnly=catalog!=null&&catalog.scheduledChat(catalog.chatId());
        if(composerControls!=null)composerControls.setVisibility(readOnly?View.GONE:View.VISIBLE);
        if(scheduledReadOnlyHint!=null)scheduledReadOnlyHint.setVisibility(readOnly?View.VISIBLE:View.GONE);
        applyCompanionSettings();
        syncChatLiteRouterQuota();
    }
    private Button composerOption(LinearLayout parent,float weight){
        Button button=action("");button.setTextSize(12);button.setSingleLine(true);
        button.setMinWidth(0);button.setMinimumWidth(0);button.setGravity(android.view.Gravity.CENTER);
        button.setEllipsize(android.text.TextUtils.TruncateAt.END);
        addComposerOption(parent,button,weight);return button;
    }
    private void addComposerOption(LinearLayout parent,Button button,float weight){
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(0,dp(44),weight);
        if(parent.getChildCount()>0)lp.setMarginStart(dp(SMALL_SPACE));
        parent.addView(button,lp);
    }
    private Button iconAction(String symbol,String description){
        Button button=action(symbol);button.setTextSize(21);button.setPadding(0,0,0,0);
        button.setMinWidth(0);button.setMinimumWidth(0);
        button.setBackground(new android.graphics.drawable.RippleDrawable(
            android.content.res.ColorStateList.valueOf(0x24ffffff),rounded(0x161b2940,0x00000000,CONTROL_RADIUS),null));
        button.setContentDescription(description);return button;
    }
    private final class MenuChevron extends android.graphics.drawable.Drawable {
        private final boolean expanded;
        MenuChevron(boolean expanded){this.expanded=expanded;setBounds(0,0,dp(10),dp(10));}
        @Override public void draw(android.graphics.Canvas canvas){
            android.graphics.Paint paint=new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
            paint.setColor(0xffa5b8d7);paint.setStyle(android.graphics.Paint.Style.STROKE);
            paint.setStrokeWidth(dp(1));paint.setStrokeCap(android.graphics.Paint.Cap.ROUND);
            android.graphics.Rect b=getBounds();float x=b.exactCenterX(),y=b.exactCenterY(),w=b.width()*.30f,h=b.height()*.18f;
            float direction=expanded?-1:1;
            android.graphics.Path path=new android.graphics.Path();
            path.moveTo(x-w,y-direction*h);path.lineTo(x,y+direction*h);path.lineTo(x+w,y-direction*h);canvas.drawPath(path,paint);
        }
        @Override public void setAlpha(int alpha){}
        @Override public void setColorFilter(android.graphics.ColorFilter filter){}
        @Override public int getOpacity(){return android.graphics.PixelFormat.TRANSLUCENT;}
    }
    private void styleMenuChip(Button button,boolean selected){
        button.setSelected(selected);
        GradientDrawable surface=selected?rounded(ACCENT_SOFT,ACCENT,CONTROL_RADIUS):rounded(0x0ff1f5ff,BORDER_SOFT,CONTROL_RADIUS);
        button.setBackgroundTintList(null);
        button.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x33ffffff),surface,null));
        button.setTextColor(selected?0xfff1f8ff:0xffced9ed);
        button.setPadding(dp(6),dp(SMALL_SPACE),dp(6),dp(SMALL_SPACE));
    }
    private void refreshComposerAccess(){
        if(composerAccess==null)return;
        ChatWorkMode mode=ui.accessMode.current();
        composerAccess.setImageDrawable(new AccessIcon(mode));
        composerAccess.setBackgroundTintList(null);
        composerAccess.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x33ffffff),
            rounded(openMenu==ComposerMenu.ACCESS?mode.selectedFill:mode.fill,mode.stroke,CONTROL_RADIUS),null));
        composerAccess.setContentDescription("Режим работы: "+mode.label+". "+mode.detail+(openMenu==ComposerMenu.ACCESS?", свернуть":", раскрыть"));
        composerAccess.setTooltipText(mode.label+" · "+mode.detail);
        composerAccess.setSelected(openMenu==ComposerMenu.ACCESS);
    }
    private final class AccessIcon extends android.graphics.drawable.Drawable {
        private final ChatWorkMode mode;
        AccessIcon(ChatWorkMode mode){this.mode=mode;}
        @Override public int getIntrinsicWidth(){return dp(22);}
        @Override public int getIntrinsicHeight(){return dp(22);}
        @Override public void draw(android.graphics.Canvas canvas){
            canvas.save();canvas.translate(getBounds().left,getBounds().top);canvas.scale(getBounds().width()/24f,getBounds().height()/24f);
            android.graphics.Paint p=new android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG);
            p.setColor(mode.color);p.setStyle(android.graphics.Paint.Style.STROKE);p.setStrokeWidth(1.7f);p.setStrokeCap(android.graphics.Paint.Cap.ROUND);p.setStrokeJoin(android.graphics.Paint.Join.ROUND);
            android.graphics.Path shield=new android.graphics.Path();shield.moveTo(12,2.5f);shield.lineTo(20,6);shield.lineTo(20,12);shield.cubicTo(20,16.5f,16.5f,19.5f,12,22);shield.cubicTo(7.5f,19.5f,4,16.5f,4,12);shield.lineTo(4,6);shield.close();canvas.drawPath(shield,p);
            if(mode==ChatWorkMode.ASK){canvas.drawLine(8.5f,12,11,14.5f,p);canvas.drawLine(11,14.5f,15.5f,9.5f,p);}else{canvas.drawLine(12,8,12,13,p);canvas.drawPoint(12,16,p);}
            canvas.restore();
        }
        @Override public void setAlpha(int alpha){}
        @Override public void setColorFilter(android.graphics.ColorFilter filter){}
        @Override public int getOpacity(){return android.graphics.PixelFormat.TRANSLUCENT;}
    }
    private void refreshComposerOptions(){
        if(composerProvider==null||composerModel==null||composerEffort==null)return;
        String model=chatModel(providerSelection.chat());
        String modelLabel=model.isEmpty()?"Модель":model;
        composerProvider.setText(providerSelection.chat().title);
        composerModel.setText(modelLabel);
        composerEffort.setText(ui.effort.label);
        composerProvider.setCompoundDrawablesRelative(null,null,new MenuChevron(openMenu==ComposerMenu.PROVIDER),null);
        composerModel.setCompoundDrawablesRelative(null,null,new MenuChevron(openMenu==ComposerMenu.MODEL),null);
        composerEffort.setCompoundDrawablesRelative(null,null,new MenuChevron(openMenu==ComposerMenu.EFFORT),null);
        composerProvider.setCompoundDrawablePadding(dp(SMALL_SPACE));composerModel.setCompoundDrawablePadding(dp(SMALL_SPACE));composerEffort.setCompoundDrawablePadding(dp(SMALL_SPACE));
        composerProvider.setContentDescription("Провайдер: "+providerSelection.chat().title+(openMenu==ComposerMenu.PROVIDER?", свернуть":", раскрыть"));
        composerModel.setContentDescription("Модель: "+modelLabel+(openMenu==ComposerMenu.MODEL?", свернуть":", раскрыть"));
        composerEffort.setContentDescription("Уровень размышления: "+ui.effort.fullLabel+(openMenu==ComposerMenu.EFFORT?", свернуть":", раскрыть"));
        composerProvider.setTooltipText(providerSelection.chat().title);
        composerModel.setTooltipText(modelLabel);
        composerEffort.setTooltipText(ui.effort.fullLabel);
        styleComposerChip(composerProvider,openMenu==ComposerMenu.PROVIDER);
        styleComposerChip(composerModel,openMenu==ComposerMenu.MODEL);
        styleComposerChip(composerEffort,openMenu==ComposerMenu.EFFORT);
        refreshComposerAccess();
        if(openMenu==ComposerMenu.MODEL)refreshModelMenu();
        syncChatLiteRouterQuota();
    }
    private void styleComposerChip(Button button,boolean selected){
        button.setSelected(selected);
        GradientDrawable surface=selected?rounded(ACCENT_SOFT,ACCENT,CONTROL_RADIUS):
            rounded(0x0ff1f5ff,0,ROW_RADIUS);
        button.setBackgroundTintList(null);
        button.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x30ffffff),surface,null));
        button.setTextColor(TEXT);button.setPadding(dp(8),0,dp(8),0);
    }
    private void hideKeyboard(View anchor){
        android.view.inputmethod.InputMethodManager keyboard=(android.view.inputmethod.InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
        if(keyboard!=null)keyboard.hideSoftInputFromWindow(anchor.getWindowToken(),0);
    }
    // Focus the conversation itself rather than an editor when returning to it.
    // No delayed focus callbacks: a later intentional tap must remain effective.
    private void deactivateChatInput(){
        if(chatPane==null||composer==null||chatPane.getVisibility()!=View.VISIBLE)return;
        closeComposerMenu();
        hideKeyboard(composer);
        chatPane.requestFocus();
        composer.clearFocus();
    }
    private void closeComposerMenu(){
        if(openMenu==ComposerMenu.NONE)return;
        openMenu=ComposerMenu.NONE;
        if(modelSearch!=null&&modelSearch.hasFocus()){hideKeyboard(modelSearch);modelSearch.clearFocus();}
        composerMenuPanel.setVisibility(View.GONE);composerMenuPanel.removeAllViews();
        modelSearch=null;modelMenuList=null;modelMenuStatus=null;modelMenuRefresh=null;composerMenuHeader=null;
        visibleMenuModels=Collections.emptyList();modelTierChips.clear();
        messageScroll.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_AUTO);
        refreshJumpToLatest();refreshComposerOptions();
    }
    private void resizeComposerMenu(){
        if(openMenu==ComposerMenu.NONE||chatBody==null||chatBody.getHeight()<=0)return;
        FrameLayout.LayoutParams lp=(FrameLayout.LayoutParams)composerMenuPanel.getLayoutParams();
        int available=Math.max(1,chatBody.getHeight()-lp.bottomMargin);
        // Fit complete short lists when possible. Larger fonts and smaller screens still scroll.
        int wanted=dp(420);
        if(openMenu!=ComposerMenu.MODEL||modelMenuList==null){
            int width=composerMenuPanel.getWidth()>0?composerMenuPanel.getWidth():chatBody.getWidth();
            if(width<=0)return;
            int contentWidth=Math.max(1,width-composerMenuPanel.getPaddingLeft()-composerMenuPanel.getPaddingRight());
            wanted=composerMenuPanel.getPaddingTop()+composerMenuPanel.getPaddingBottom();
            if(composerMenuHeader!=null){
                composerMenuHeader.measure(View.MeasureSpec.makeMeasureSpec(contentWidth,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(0,View.MeasureSpec.UNSPECIFIED));
                wanted+=composerMenuHeader.getMeasuredHeight();
            }
            if(composerMenuPanel.getChildCount()>1&&composerMenuPanel.getChildAt(1) instanceof ScrollView){
                ScrollView scroll=(ScrollView)composerMenuPanel.getChildAt(1);
                View rows=scroll.getChildAt(0);
                if(rows!=null){
                    rows.measure(View.MeasureSpec.makeMeasureSpec(contentWidth,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(0,View.MeasureSpec.UNSPECIFIED));
                    wanted+=rows.getMeasuredHeight();
                }
            }
        }
        int height=Math.min(wanted,available);
        if(lp.height!=height){lp.height=height;composerMenuPanel.setLayoutParams(lp);}
    }
    private boolean beginComposerMenu(ComposerMenu menu,String title){
        boolean wasOpen=openMenu==menu;
        closeComposerMenu();
        if(wasOpen)return false;
        if(composer.hasFocus()){hideKeyboard(composer);composer.clearFocus();}
        openMenu=menu;
        LinearLayout header=new LinearLayout(this);composerMenuHeader=header;header.setGravity(android.view.Gravity.CENTER_VERTICAL);
        TextView name=heading(title,15);name.setPadding(dp(SMALL_SPACE),0,0,0);name.setMaxLines(1);name.setEllipsize(android.text.TextUtils.TruncateAt.END);
        header.addView(name,new LinearLayout.LayoutParams(0,-2,1));
        Button close=iconAction("×","Свернуть список");
        header.addView(close,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        close.setOnClickListener(v->closeComposerMenu());
        composerMenuPanel.addView(header,new LinearLayout.LayoutParams(-1,-2));
        composerMenuPanel.setVisibility(View.VISIBLE);composerMenuPanel.requestFocus();
        messageScroll.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        refreshJumpToLatest();
        composerMenuPanel.post(()->resizeComposerMenu());refreshComposerOptions();return true;
    }
    private LinearLayout menuScroll(){
        ScrollView scroll=new ScrollView(this);scroll.setFillViewport(false);
        LinearLayout rows=vertical();scroll.addView(rows,new ScrollView.LayoutParams(-1,-2));
        composerMenuPanel.addView(scroll,new LinearLayout.LayoutParams(-1,0,1));return rows;
    }
    private View menuChoice(String title,String detail,boolean selected){
        LinearLayout row=new LinearLayout(this);row.setGravity(android.view.Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(dp(TOUCH_SIZE));row.setPadding(dp(SPACE),dp(6),dp(SPACE),dp(6));
        GradientDrawable surface=selected?rounded(0xff30445e,0x887d9fc8,ROW_RADIUS):rounded(0x001c2a42,0x00000000,ROW_RADIUS);
        row.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x30ffffff),surface,null));
        LinearLayout texts=vertical();
        TextView primary=label(title,14,TEXT);primary.setMaxLines(2);primary.setEllipsize(android.text.TextUtils.TruncateAt.END);texts.addView(primary);
        if(!detail.isEmpty()){TextView subtitle=label(detail,11,0xff9aaecb);subtitle.setMaxLines(1);subtitle.setEllipsize(android.text.TextUtils.TruncateAt.END);texts.addView(subtitle);}
        row.addView(texts,new LinearLayout.LayoutParams(0,-2,1));
        TextView mark=label(selected?"✓":"",18,0xffa4edff);mark.setGravity(android.view.Gravity.CENTER);
        row.addView(mark,new LinearLayout.LayoutParams(dp(24),-2));
        row.setContentDescription(title+(detail.isEmpty()?"":", "+detail)+(selected?", выбрано":""));
        row.setSelected(selected);
        return row;
    }
    private void appendMenuChoice(LinearLayout rows,String title,String detail,boolean selected,Runnable onClick){
        View row=menuChoice(title,detail,selected);
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);rows.addView(row,lp);
        row.setFocusable(true);row.setOnClickListener(v->onClick.run());
    }
    private void chooseComposerProvider(){
        if(!beginComposerMenu(ComposerMenu.PROVIDER,"Провайдер"))return;
        LinearLayout rows=menuScroll();
        for(RouterProvider provider:RouterProvider.values()){
            boolean saved=ProviderSecret.isSaved(this,provider);
            appendMenuChoice(rows,provider.title,saved?"":"Нужен ключ",providerSelection.chat()==provider,()->{
                closeComposerMenu();
                switchChatProvider(provider);
                if(!saved)openProviderSettings(provider);
            });
        }
    }
    private void chooseComposerModel(){
        if(!beginComposerMenu(ComposerMenu.MODEL,"Модель"))return;
        if(!chatProviderKeySaved()){
            LinearLayout rows=menuScroll();
            appendMenuChoice(rows,"Настроить API-ключ","",false,()->{closeComposerMenu();openProviderSettings(providerSelection.chat());});
            return;
        }
        final RouterProvider provider=providerSelection.chat();
        String current=chatModel(provider);
        modelMenuTier=provider==RouterProvider.DEEPSEEK||(!current.isEmpty()&&!provider.isFree(current,routFreeModels))?ModelTierFilter.MenuTier.PAID:ModelTierFilter.MenuTier.FREE;
        modelSearch=new EditText(this);modelSearch.setSingleLine(true);modelSearch.setHint("Поиск модели");
        modelSearch.setSaveEnabled(false);modelSearch.setImeOptions(android.view.inputmethod.EditorInfo.IME_ACTION_DONE);styleField(modelSearch);modelSearch.setTextSize(14);
        composerMenuPanel.addView(modelSearch,new LinearLayout.LayoutParams(-1,-2));
        modelSearch.setOnEditorActionListener((v,id,event)->{
            if(id!=android.view.inputmethod.EditorInfo.IME_ACTION_DONE)return false;
            hideKeyboard(modelSearch);modelSearch.clearFocus();composerMenuPanel.requestFocus();return true;
        });
        LinearLayout chips=new LinearLayout(this);chips.setGravity(android.view.Gravity.CENTER_VERTICAL);
        ModelTierFilter.MenuTier[] tiers=ModelTierFilter.MenuTier.values();
        String[] tierNames={"Бесплатные","Платные","Все"};
        for(int i=0;i<tiers.length;i++){
            final ModelTierFilter.MenuTier tier=tiers[i];
            Button chip=composerOption(chips,1f);chip.setText(tierNames[i]);chip.setContentDescription("Фильтр: "+tierNames[i]);
            modelTierChips.add(chip);chip.setOnClickListener(v->{modelMenuTier=tier;refreshModelMenu();});
        }
        LinearLayout.LayoutParams chipParams=new LinearLayout.LayoutParams(-1,-2);chipParams.topMargin=dp(5);composerMenuPanel.addView(chips,chipParams);
        modelMenuRefresh=iconAction("↻","Обновить список моделей");
        composerMenuHeader.addView(modelMenuRefresh,1,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        modelMenuRefresh.setOnClickListener(v->loadModelCatalog());
        modelMenuStatus=label("",11,MUTED);modelMenuStatus.setMaxLines(2);modelMenuStatus.setPadding(dp(SMALL_SPACE),dp(SMALL_SPACE),dp(SMALL_SPACE),dp(SMALL_SPACE));
        composerMenuPanel.addView(modelMenuStatus,new LinearLayout.LayoutParams(-1,-2));
        modelMenuList=new ListView(this);modelMenuList.setDivider(null);modelMenuList.setDividerHeight(0);
        modelMenuList.setVerticalScrollBarEnabled(true);modelMenuList.setScrollbarFadingEnabled(true);
        composerMenuPanel.addView(modelMenuList,new LinearLayout.LayoutParams(-1,0,1));
        modelMenuList.setOnItemClickListener((parent,view,position,id)->{
            if(openMenu!=ComposerMenu.MODEL||provider!=providerSelection.chat()||position<0||position>=visibleMenuModels.size())return;
            String selected=visibleMenuModels.get(position);
            if(!modelCatalogLoaded||!modelCatalog.contains(selected))return;
            closeComposerMenu();
            ui.models.put(provider,selected);saveChatRoute();
            getPreferences(0).edit().putString(provider.modelPref(),selected).apply();
            refreshComposerOptions();
        });
        modelSearch.addTextChangedListener(new TextWatcher(){
            @Override public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            @Override public void onTextChanged(CharSequence s,int start,int before,int count){refreshModelMenu();}
            @Override public void afterTextChanged(Editable s){}
        });
        if(!modelCatalogLoaded&&!catalogRequests.busy())loadModelCatalog();
        refreshModelMenu();
    }
    private void refreshModelMenu(){
        if(openMenu!=ComposerMenu.MODEL||modelMenuList==null||modelSearch==null)return;
        for(int i=0;i<modelTierChips.size();i++)styleMenuChip(modelTierChips.get(i),ModelTierFilter.MenuTier.values()[i]==modelMenuTier);
        modelMenuRefresh.setEnabled(chatProviderKeySaved()&&!catalogRequests.busy());
        final RouterProvider provider=providerSelection.chat();
        final HashSet<String> free=new HashSet<>(routFreeModels);
        final String selected=chatModel(provider);
        List<String> previous=visibleMenuModels;
        visibleMenuModels=ModelTierFilter.search(modelCatalog,provider,free,modelMenuTier,modelSearch.getText().toString());
        String menuStatus=catalogRequests.busy()?"Загрузка…":!modelCatalogError.isEmpty()?modelCatalogError:!modelCatalogLoaded?"Список недоступен":visibleMenuModels.isEmpty()?"Ничего не найдено":"";
        modelMenuStatus.setText(menuStatus);modelMenuStatus.setVisibility(menuStatus.isEmpty()?View.GONE:View.VISIBLE);
        final ModelTierFilter.MenuTier displayedTier=modelMenuTier;
        int first=modelMenuList.getFirstVisiblePosition();
        View firstRow=modelMenuList.getChildAt(0);int top=firstRow==null?0:firstRow.getTop();
        modelMenuList.setAdapter(new ArrayAdapter<String>(this,android.R.layout.simple_list_item_1,visibleMenuModels){
            @Override public View getView(int position,View convertView,android.view.ViewGroup parent){
                String model=getItem(position);
                return menuChoice(model,ModelTierFilter.menuDetail(provider.isFree(model,free),displayedTier),model.equals(selected));
            }
        });
        if(previous.equals(visibleMenuModels))modelMenuList.setSelectionFromTop(first,top);
        else if(modelSearch.length()==0){
            int index=visibleMenuModels.indexOf(selected);if(index>=0)modelMenuList.setSelection(index);
        }
    }
    private void chooseComposerEffort(){
        if(!beginComposerMenu(ComposerMenu.EFFORT,"Уровень размышления"))return;
        LinearLayout rows=menuScroll();
        for(ChatEffort effort:ChatEffort.values()){
            appendMenuChoice(rows,effort.fullLabel,"",ui.effort==effort,()->{
                ui.effort=effort;saveChatRoute();getPreferences(0).edit().putString("chat_reasoning_effort",effort.id).apply();closeComposerMenu();
            });
        }
        composerMenuHeader.setContentDescription("Уровень размышления. Поддержка зависит от модели.");
    }
    private android.content.SharedPreferences chatAccessPreferences(){
        return getSharedPreferences("chat_work_modes",MODE_PRIVATE);
    }
    private String chatAccessScope(){return chatAccessScope(ui);}
    private String chatAccessScope(ChatRuntime run){
        if(catalog==null||AssistantPrompt.CHAT_ID.equals(run.id)||ChatCatalog.isPersonalChat(run.id))return "";
        ChatCatalog.Item project=catalog.project(catalog.projectForChat(run.id));
        if(project==null)return "";
        return ChatWorkMode.scope(run.id,project.id,project.githubAccountId,project.repository,project.branch,
            githubSession,getPreferences(0).getBoolean("use_github_account",false));
    }
    private void restoreChatAccess(){restoreChatAccess(ui);}
    private void restoreChatAccess(ChatRuntime run){
        if(catalog==null)return;
        String chat=run.id,scope=chatAccessScope(run);
        String saved=chatAccessPreferences().getString(chat,"");
        if(!saved.isEmpty()&&!saved.equals(scope)){
            if(!chatAccessPreferences().edit().remove(chat).commit())accessPersistenceFailed.add(chat);saved="";
        }
        run.accessMode.restore(scope,accessPersistenceFailed.contains(chat)?"":saved);
        if(ui==run)refreshComposerAccess();
    }
    private void setChatAccess(ChatWorkMode mode,String expectedScope){
        String chat=catalog.chatId(),scope=chatAccessScope();
        if(!scope.equals(expectedScope)||scope.isEmpty())return;
        android.content.SharedPreferences.Editor edit=chatAccessPreferences().edit();
        if(mode==ChatWorkMode.FULL)edit.putString(chat,scope);else edit.remove(chat);
        if(!edit.commit()){
            accessPersistenceFailed.add(chat);ui.accessMode.reset();refreshComposerAccess();
            Toast.makeText(this,"Не удалось сохранить режим доступа.",Toast.LENGTH_LONG).show();return;
        }
        accessPersistenceFailed.remove(chat);restoreChatAccess();
    }
    private void chooseComposerAccess(){
        if(ChatCatalog.isPersonalChat(catalog.chatId()))return;
        restoreChatAccess();
        final String expectedScope=chatAccessScope();
        if(!beginComposerMenu(ComposerMenu.ACCESS,"Режим работы"))return;
        LinearLayout rows=menuScroll();
        for(ChatWorkMode mode:ChatWorkMode.values()){
            LinearLayout choice=(LinearLayout)menuChoice(mode.label,mode.detail,ui.accessMode.current()==mode);
            LinearLayout texts=(LinearLayout)choice.getChildAt(0);
            TextView title=(TextView)texts.getChildAt(0);title.setTextColor(mode.color);
            AccessIcon icon=new AccessIcon(mode);icon.setBounds(0,0,dp(22),dp(22));title.setCompoundDrawables(icon,null,null,null);title.setCompoundDrawablePadding(dp(8));
            ((TextView)texts.getChildAt(1)).setMaxLines(3);
            choice.setFocusable(true);rows.addView(choice,new LinearLayout.LayoutParams(-1,-2));
            choice.setOnClickListener(v->{
                if(mode==ChatWorkMode.ASK||mode==ui.accessMode.current()){
                    setChatAccess(mode,expectedScope);closeComposerMenu();return;
                }
                closeComposerMenu();
                new EvaDialogBuilder().setTitle("Полный доступ").setDangerousPositive()
                    .setMessage("Ева сможет публиковать проверенные изменения в привязанный репозиторий и ветку без дополнительных запросов. Запись в другие репозитории и ветки заблокирована. Разрешения инструментов не меняются. Режим сохраняется только в этом чате и для текущей привязки проекта. Смена аккаунта, ветки или репозитория требует нового разрешения.")
                    .setNegativeButton("Отмена",null).setPositiveButton("Разрешить",(dialog,which)->setChatAccess(ChatWorkMode.FULL,expectedScope)).show();
            });
        }
    }
    private void closeHomeSearch(){
        if(homeSearch==null||homeSearch.getVisibility()!=View.VISIBLE)return;
        homeSearch.setText("");homeSearch.clearFocus();homeSearch.setVisibility(View.GONE);
        android.view.inputmethod.InputMethodManager keyboard=(android.view.inputmethod.InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
        if(keyboard!=null)keyboard.hideSoftInputFromWindow(homeSearch.getWindowToken(),0);
    }
    private void styleHomeRow(Button button){
        button.setMinWidth(0);button.setMinimumWidth(0);button.setTextSize(14);
        button.setPadding(dp(4),dp(2),dp(4),dp(2));button.setMinHeight(dp(TOUCH_SIZE));button.setMinimumHeight(dp(TOUCH_SIZE));
        button.setBackgroundTintList(null);
        button.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x26ffffff),
            rounded(0x001b2940,0,8),rounded(0xffffffff,0,8)));
    }
    private Button homeIcon(String symbol,String description){
        Button button=iconAction(symbol,description);styleHomeRow(button);button.setTextSize(21);return button;
    }
    private void homeDivider(LinearLayout parent){
        View line=new View(this);line.setBackgroundColor(0x224f6988);parent.addView(line,new LinearLayout.LayoutParams(-1,dp(1)));
    }
    private void persistHomeExpansion(){
        getPreferences(0).edit().putStringSet("home_expanded_projects",new HashSet<>(expandedProjects))
            .putStringSet("home_expanded_archives",new HashSet<>(expandedArchives)).apply();
    }
    private void createHomeChat(String project){
        if(githubAccountBusy)return;
        rememberDraft();catalog.addChat(project);restoreDraft();showSelectedChat();
    }
    private List<ChatCatalog.Item> matchingHomeChats(List<ChatCatalog.Item> items,String query,boolean projectMatches){
        ArrayList<ChatCatalog.Item> result=new ArrayList<>();
        for(ChatCatalog.Item item:items)if(projectMatches||HomeChatIndex.matches(query,ChatTitle.display(item.name)))result.add(item);
        return result;
    }
    private void renderHome(){
        homeProjects.removeAllViews();homeRecent.removeAllViews();homeChatStatuses.clear();homeChatCreates.clear();
        while(homeActions.size()>homeHeaderActionCount)homeActions.remove(homeActions.size()-1);
        homeChatMenus.clear();homeChatOpens.clear();
        String query=homeSearch.getText().toString().trim();boolean searching=!query.isEmpty();
        if(!searching||HomeChatIndex.matches(query,ChatCatalog.PERSONAL_CHAT_TITLE,"Eva personal chat"))addPersonalChatRow();
        for(ChatCatalog.Item project:catalog.projects()){
            boolean current=!ChatCatalog.isPersonalChat(catalog.chatId())&&project.id.equals(catalog.activeProject().id);
            boolean returnToCurrent=false;
            for(ChatCatalog.Item chat:catalog.chats(project.id)){
                ChatRuntime run=runtimeIfPresent(chat.id);
                if(run!=null&&run.working()){returnToCurrent=true;break;}
            }
            final boolean workingProject=returnToCurrent;
            boolean projectMatches=HomeChatIndex.matches(query,project.name,project.repository,project.branch);
            List<ChatCatalog.Item> active=matchingHomeChats(catalog.chats(project.id),query,projectMatches||workingProject);
            List<ChatCatalog.Item> archived=matchingHomeChats(catalog.archivedChats(project.id),query,projectMatches);
            if(!projectMatches&&active.isEmpty()&&archived.isEmpty()&&!workingProject)continue;
            LinearLayout projectCard=vertical();
            String override=getPreferences(0).getString("cover_"+project.id,"");
            int artwork=ProjectCover.resolve(project.id,project.name,project.repository,override).resource;
            projectCard.setBackground(scene(artwork,false,current?0x9961f6c6:0x5577a4c6));
            projectCard.setPadding(dp(6),dp(5),dp(4),dp(5));
            LinearLayout.LayoutParams projectLp=new LinearLayout.LayoutParams(-1,-2);projectLp.bottomMargin=dp(10);homeProjects.addView(projectCard,projectLp);
            boolean expanded=searching||expandedProjects.contains(project.id)||workingProject;
            LinearLayout projectHeader=new LinearLayout(this);projectHeader.setGravity(android.view.Gravity.CENTER_VERTICAL);projectCard.addView(projectHeader);
            LinearLayout toggle=new LinearLayout(this);toggle.setGravity(android.view.Gravity.CENTER_VERTICAL);toggle.setMinimumHeight(dp(TOUCH_SIZE));toggle.setPadding(dp(4),dp(2),dp(2),dp(2));
            toggle.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x26ffffff),rounded(0x001b2940,0,8),rounded(0xffffffff,0,8)));
            toggle.setFocusable(true);toggle.setContentDescription((expanded?"Свернуть проект ":"Раскрыть проект ")+project.name);
            ImageView chevron=new ImageView(this);
            chevron.setImageDrawable(new MenuChevron(false));
            chevron.setRotation(expanded?0f:-90f);
            chevron.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            toggle.addView(chevron,new LinearLayout.LayoutParams(dp(16),dp(16)));
            ImageView folder=new ImageView(this);folder.setImageDrawable(new NavIcon(project.repository.isEmpty()?5:12));folder.setSelected(current);folder.setPadding(dp(5),dp(5),dp(5),dp(5));folder.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);toggle.addView(folder,new LinearLayout.LayoutParams(dp(32),dp(32)));
            LinearLayout titles=vertical();titles.setPadding(dp(6),0,0,0);toggle.addView(titles,new LinearLayout.LayoutParams(0,-2,1));
            TextView name=heading(project.name,15);name.setSingleLine(true);name.setEllipsize(android.text.TextUtils.TruncateAt.END);titles.addView(name);
            if(!searching&&!expanded){
                titles.addView(label(SettingsPresentation.chatCount(active.size()),12,0xffc2dbed));
            }
            if(!project.repository.isEmpty()){
                TextView binding=label(project.repository+" · "+project.branch,11,MUTED);binding.setSingleLine(true);binding.setEllipsize(android.text.TextUtils.TruncateAt.END);titles.addView(binding);
            }
            projectHeader.addView(toggle,new LinearLayout.LayoutParams(0,-2,1));
            toggle.setOnClickListener(v->{if(searching||workingProject)return;if(!expandedProjects.add(project.id))expandedProjects.remove(project.id);persistHomeExpansion();renderHome();});
            Button add=homeIcon("+","Создать чат в проекте "+project.name);projectHeader.addView(add,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));homeChatCreates.add(add);
            add.setOnClickListener(v->createHomeChat(project.id));
            Button menu=homeIcon("⋯","Действия с проектом "+project.name);projectHeader.addView(menu,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));homeActions.add(menu);
            menu.setOnClickListener(v->showProjectMenu(menu,project));
            if(!expanded)continue;
            LinearLayout children=vertical();children.setPadding(0,dp(3),0,dp(3));
            if(!active.isEmpty()||!archived.isEmpty())children.setBackground(rounded(0xdd0a1727,0,10));
            projectCard.addView(children);
            for(ChatCatalog.Item chat:active)addChatRow(children,project,chat,false);
            if(!searching&&SettingsPresentation.showEmptyProject(active.size(),archived.size())){
                TextView hint=label("Нет чатов",12,MUTED);hint.setPadding(dp(58),0,dp(8),dp(6));children.addView(hint);
            }
            if(!archived.isEmpty()){
                boolean archiveOpen=searching||expandedArchives.contains(project.id);
                Button archive=action((archiveOpen?"⌄  ":"›  ")+"Архив ("+archived.size()+")");styleHomeRow(archive);archive.setTextSize(12);archive.setGravity(android.view.Gravity.CENTER_VERTICAL|android.view.Gravity.START);
                archive.setContentDescription((archiveOpen?"Свернуть":"Открыть")+" архив проекта "+project.name);
                children.addView(archive);archive.setOnClickListener(v->{if(searching)return;if(!expandedArchives.add(project.id))expandedArchives.remove(project.id);persistHomeExpansion();renderHome();});
                if(archiveOpen)for(ChatCatalog.Item chat:archived)addChatRow(children,project,chat,false);
            }
        }
        if(homeProjects.getChildCount()==0){TextView empty=label("Ничего не найдено",13,MUTED);empty.setPadding(dp(8),dp(12),dp(8),dp(12));homeProjects.addView(empty);}
        if(!searching)renderRecentHomeChats();
        homeRecent.setVisibility(homeRecent.getChildCount()>0?View.VISIBLE:View.GONE);
        if(hiveProjects!=null)hiveProjects.setText("Локальные проекты: "+catalog.projects().size());
        updateHomeAvailability();
    }
    // Independent permanent entry: no project menu, history survives reopening.
    private void addPersonalChatRow(){
        LinearLayout card=vertical();card.setPadding(dp(6),dp(4),dp(6),dp(4));
        card.setBackground(ChatCatalog.isPersonalChat(catalog.chatId())?gradient(new int[]{0x403faeea,0x336d78db},0x407ac7fa,14):compactGlass());
        Button open=action(companionText(ChatCatalog.PERSONAL_CHAT_TITLE,"Eva personal chat"));
        styleHomeRow(open);open.setMinHeight(dp(TOUCH_SIZE));open.setGravity(Gravity.CENTER_VERTICAL|Gravity.START);
        open.setTextSize(15);open.setPadding(dp(12),dp(8),dp(12),dp(8));
        NavIcon icon=new NavIcon(6);icon.setBounds(0,0,dp(22),dp(22));open.setCompoundDrawables(icon,null,null,null);open.setCompoundDrawablePadding(dp(12));
        open.setSelected(ChatCatalog.isPersonalChat(catalog.chatId()));
        open.setContentDescription(companionText("Открыть личный чат Евы","Open Eva personal chat"));
        card.addView(open);homeChatOpens.put(open,ChatCatalog.PERSONAL_CHAT_ID);
        TextView activity=label("",12,0xff80dfb4);activity.setPadding(dp(45),0,dp(8),dp(6));activity.setVisibility(View.GONE);
        homeChatStatuses.put(activity,ChatCatalog.PERSONAL_CHAT_ID);card.addView(activity);
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.bottomMargin=dp(10);homeProjects.addView(card,lp);
        open.setOnClickListener(v->openPersonalChat());
    }
    private void openPersonalChat(){
        if(githubAccountBusy)return;
        rememberDraft();catalog.openPersonalChat();restoreDraft();selectPage(0);showSelectedChat();
    }
    private List<String> recentHomeIds(){
        ArrayList<String> ids=new ArrayList<>();
        try{JSONArray saved=new JSONArray(getPreferences(0).getString("home_recent_chats","[]"));for(int i=0;i<saved.length();i++)ids.add(saved.getString(i));}catch(JSONException ignored){}
        return ids;
    }
    private void recordHomeChat(){
        String id=catalog.chatId();if(id.isEmpty()||ChatCatalog.isPersonalChat(id))return;
        List<String> previous=recentHomeIds();List<String> updated=HomeChatIndex.touch(previous,id);
        android.content.SharedPreferences.Editor edit=getPreferences(0).edit().putString("home_recent_chats",new JSONArray(updated).toString()).putLong("home_recent_at_"+id,System.currentTimeMillis());
        for(String old:previous)if(!updated.contains(old))edit.remove("home_recent_at_"+old);
        edit.apply();
    }
    private void renderRecentHomeChats(){
        int shown=0;
        for(String id:recentHomeIds()){
            for(ChatCatalog.Item project:catalog.projects())for(ChatCatalog.Item chat:catalog.chats(project.id)){
                if(!id.equals(chat.id))continue;
                if(shown==0){TextView recentHeading=heading("Недавние чаты",15);recentHeading.setPadding(dp(4),0,0,dp(4));homeRecent.addView(recentHeading);}
                addChatRow(homeRecent,project,chat,true);shown++;
            }
            if(shown>=5)break;
        }
    }
    private void chooseCover(ChatCatalog.Item project){
        String key="cover_"+project.id;
        String selected=getPreferences(0).getString(key,"");
        ProjectCover automatic=ProjectCover.resolve(project.id,project.name,project.repository,"");
        LinearLayout list=vertical();
        EvaDialog dialog=new EvaDialogBuilder().setTitle("Обложка проекта")
            .setView(list).setNegativeButton("Отмена",null).create();
        ProjectCover[] covers=ProjectCover.values();
        for(int i=-1;i<covers.length;i++){
            ProjectCover cover=i<0?automatic:covers[i];
            String choice=i<0?"":cover.name();
            boolean checked=selected.equals(choice);
            String title=i<0?"Автоматически · "+cover.title:cover.title;
            Button preview=action(checked?"✓  "+title:title);
            preview.setGravity(Gravity.START|Gravity.CENTER_VERTICAL);
            preview.setBackground(scene(cover.resource,false,checked?0xff61edff:0x556391ae));
            preview.setSelected(checked);
            preview.setMinHeight(dp(68));
            preview.setShadowLayer(dp(4),0,1,0xff000000);
            LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);
            lp.bottomMargin=dp(6);
            list.addView(preview,lp);
            preview.setOnClickListener(v->{
                android.content.SharedPreferences.Editor edit=getPreferences(0).edit();
                if(choice.isEmpty())edit.remove(key);else edit.putString(key,choice);
                edit.apply();dialog.dismiss();renderHome();
            });
        }
        dialog.show();
    }
    private void showProjectMenu(View anchor,ChatCatalog.Item project){
        if(anyChatWork()||githubAccountBusy)return;
        EvaPopupMenu menu=new EvaPopupMenu(anchor);
        menu.getMenu().add(0,1,0,"Переименовать");
        menu.getMenu().add(0,4,3,"Обложка проекта");
        menu.getMenu().add(0,2,1,project.repository.isEmpty()?"Подключить репозиторий":"Изменить репозиторий");
        if(!project.repository.isEmpty())menu.getMenu().add(0,3,2,"Открыть на GitHub");
        menu.setOnMenuItemClickListener(item->{
            if(anyChatWork()||githubAccountBusy)return false;
            switch(item.getItemId()){
                case 1: askName("Переименовать проект",project.name,"Сохранить",name->{catalog.renameProject(project.id,name);renderHome();});return true;
                case 4: chooseCover(project);return true;
                case 2: projectGithubOptions(project.id,project.name);return true;
                case 3:
                    if(!GithubPicker.validRepository(project.repository))return false;
                    try{startActivity(new Intent(Intent.ACTION_VIEW,Uri.parse("https://github.com/"+project.repository)));}
                    catch(android.content.ActivityNotFoundException e){projectGithubError("Браузер недоступен");}
                    return true;
                default:return false;
            }
        });menu.show();
    }
    private void addChatRow(LinearLayout card,ChatCatalog.Item project,ChatCatalog.Item chat,boolean recent){
        String displayName=ChatTitle.display(chat.name);
        String draftLabel=chat.scheduled?lr(" · Автозадача"," · Scheduled task"):chatDrafts.hasDraft(chat.id)||attachmentDrafts.has(chat.id)?" · Черновик":"";
        boolean current=!chat.archived&&chat.id.equals(catalog.chatId());
        Button open=action(displayName+draftLabel);styleHomeRow(open);
        open.setSelected(current&&!recent);
        open.setPadding(dp(recent?4:26),dp(5),dp(4),dp(5));
        if(recent){
            long at=getPreferences(0).getLong("home_recent_at_"+chat.id,0);
            String time=at>0?" · "+android.text.format.DateUtils.getRelativeTimeSpanString(at,System.currentTimeMillis(),android.text.format.DateUtils.MINUTE_IN_MILLIS):"";
            String title=displayName+draftLabel;
            android.text.SpannableString recentText=new android.text.SpannableString(title+"\n"+project.name+time);
            int start=title.length()+1;
            recentText.setSpan(new android.text.style.RelativeSizeSpan(.83f),start,recentText.length(),android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            recentText.setSpan(new android.text.style.ForegroundColorSpan(MUTED),start,recentText.length(),android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            open.setText(recentText);
        }
        NavIcon chatIcon=new NavIcon(6);chatIcon.setBounds(0,0,dp(18),dp(18));open.setCompoundDrawables(chatIcon,null,null,null);open.setCompoundDrawablePadding(dp(recent?6:14));
        open.setMaxLines(2);open.setEllipsize(android.text.TextUtils.TruncateAt.END);
        open.setGravity(android.view.Gravity.CENTER_VERTICAL|android.view.Gravity.START);
        open.setContentDescription((chat.archived?"Архивный чат ":"Открыть чат ")+displayName+draftLabel+", проект "+project.name);
        LinearLayout row=new LinearLayout(this);row.setGravity(android.view.Gravity.CENTER_VERTICAL);
        row.addView(open,new LinearLayout.LayoutParams(0,-2,1));homeChatOpens.put(open,chat.id);
        Button menu=homeIcon("⋯","Действия с чатом "+displayName);
        row.addView(menu,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));homeChatMenus.put(menu,chat.id);
        LinearLayout rowBox=vertical();
        if(recent){rowBox.setBackground(compactGlass());rowBox.setPadding(dp(6),dp(2),dp(6),dp(2));}
        else if(current)rowBox.setBackground(gradient(new int[]{0x403faeea,0x336d78db},0x407ac7fa,14));
        rowBox.addView(row);
        TextView activity=label("",12,0xff80dfb4);activity.setPadding(dp(58),0,dp(8),dp(6));
        activity.setVisibility(View.GONE);homeChatStatuses.put(activity,chat.id);rowBox.addView(activity);
        LinearLayout.LayoutParams rowLp=new LinearLayout.LayoutParams(-1,-2);if(recent)rowLp.topMargin=dp(4);
        card.addView(rowBox,rowLp);
        menu.setOnClickListener(v->showChatMenu(menu,chat));
        open.setOnLongClickListener(v->{showChatMenu(open,chat);return true;});
        row.setOnLongClickListener(v->{showChatMenu(open,chat);return true;});
        open.setOnClickListener(v->{
            if(githubAccountBusy||deletingChats.contains(chat.id)||catalog.projectForChat(chat.id).isEmpty())return;
            if(chat.archived){showChatMenu(open,chat);return;}
            rememberDraft();catalog.selectProject(project.id);catalog.selectChat(chat.id);restoreDraft();showSelectedChat();
        });
    }
    private boolean canManageChat(String id){
        if(ChatCatalog.isPersonalChat(id)||githubAccountBusy||catalog.projectForChat(id).isEmpty()||deletingChats.contains(id))return false;
        if(AssistantPrompt.CHAT_ID.equals(id)&&AssistantConversation.state().busy())return false;
        ChatRuntime run=runtimeIfPresent(id);
        return run==null||!run.working();
    }
    private void showChatMenu(View anchor,ChatCatalog.Item chat){
        if(!canManageChat(chat.id))return;
        EvaPopupMenu menu=new EvaPopupMenu(anchor);
        menu.getMenu().add(0,1,0,"Переименовать");
        menu.getMenu().add(0,2,1,chat.archived?"Восстановить из архива":"Архивировать");
        if(!chat.scheduled)menu.getMenu().add(0,3,2,"Удалить");
        menu.setOnMenuItemClickListener(item->{
            if(!canManageChat(chat.id))return true;
            switch(item.getItemId()){
                case 1:
                    askName("Переименовать чат",chat.name,"Сохранить",()->canManageChat(chat.id),
                        name->{catalog.renameChat(chat.id,name);updateChatTitles();renderHome();});return true;
                case 2:
                    String previous=catalog.chatId();
                    if(chat.id.equals(previous))rememberDraft();
                    catalog.setArchived(chat.id,!chat.archived);
                    if(!previous.equals(catalog.chatId())){restoreDraft();updateChatTitles();}
                    renderHome();
                    Toast.makeText(this,chat.archived?"Чат восстановлен":"Чат перемещён в архив",Toast.LENGTH_SHORT).show();return true;
                case 3: confirmDeleteChat(chat);return true;
                default: return false;
            }
        });
        menu.show();
    }
    private void confirmDeleteChat(ChatCatalog.Item chat){
        if(chat.scheduled||!canManageChat(chat.id))return;
        new EvaDialogBuilder().setTitle("Удалить чат?").setDangerousPositive()
            .setMessage("«"+ChatTitle.display(chat.name)+"» и его история будут удалены. Восстановить чат не получится.")
            .setNegativeButton("Отмена",null).setPositiveButton("Удалить",(dialog,which)->deleteChat(chat)).show();
    }
    private void deleteChat(ChatCatalog.Item chat){
        if(chat.scheduled||!canManageChat(chat.id))return;
        if(attachmentPickerChat.equals(chat.id)||attachmentReadingChat.equals(chat.id)||imageDrafts.isImporting(chat.id)){
            Toast.makeText(this,companionText("Дождитесь завершения выбора вложения.","Wait for attachment selection to finish."),Toast.LENGTH_SHORT).show();return;
        }
        if(chat.id.equals(catalog.chatId()))rememberDraft();
        deletingChats.add(chat.id);updateHomeAvailability();updateSendAvailability();
        new Thread(()->{
            String result;
            try{result=NativeBridge.deleteChat(getFilesDir().getAbsolutePath(),chat.id);}catch(Exception|LinkageError e){result=null;}
            final boolean deleted="OK".equals(result);
            runOnUiThread(()->{
                if(isDestroyed())return;
                deletingChats.remove(chat.id);
                if(deleted){
                    boolean selected=chat.id.equals(catalog.chatId());
                    catalog.removeChat(chat.id);removeChatRoute(chat.id);chatAccessPreferences().edit().remove(chat.id).commit();chatDrafts.put(chat.id,"");replyDrafts.put(chat.id,"");attachmentDrafts.clear(chat.id);
                    dispatchSlots.cancelWaiting(chat.id);
                    if(AssistantPrompt.CHAT_ID.equals(chat.id)&&!AssistantConversation.resetDisplay(this))
                        Toast.makeText(this,"Не удалось очистить незавершённый голосовой запрос.",Toast.LENGTH_LONG).show();
                    try{pendingDrafts.clear(chat.id);}catch(Exception ignored){}
                    try{imageDrafts.clearChat(chat.id);}catch(IOException ignored){}imageDraftCache.remove(chat.id);loadedImageDrafts.remove(chat.id);brokenImageDrafts.remove(chat.id);
                    if(selected){restoreDraft();updateChatTitles();}
                    chats.remove(chat.id);
                    Toast.makeText(this,"Чат удалён",Toast.LENGTH_SHORT).show();
                }else Toast.makeText(this,"Не удалось удалить чат. Повторите попытку.",Toast.LENGTH_LONG).show();
                renderHome();updateSendAvailability();
            });
        }).start();
    }
    private void updateHomeAvailability(){
        boolean busy=anyChatWork()||githubAccountBusy;
        for(Button button:homeActions)button.setEnabled(!busy);
        for(Button button:homeChatCreates)button.setEnabled(!githubAccountBusy);
        for(java.util.Map.Entry<Button,String> row:homeChatMenus.entrySet())row.getKey().setEnabled(canManageChat(row.getValue()));
        for(java.util.Map.Entry<Button,String> row:homeChatOpens.entrySet())
            row.getKey().setEnabled(!githubAccountBusy&&!deletingChats.contains(row.getValue()));
        for(java.util.Map.Entry<TextView,String> row:homeChatStatuses.entrySet()){
            ChatRuntime run=runtimeIfPresent(row.getValue());String activity="";
            if(run!=null){
                if(run.githubReview)activity=run.githubPublishing?companionText("● Публикует изменения","● Publishing"):companionText("● Ожидает решения","● Needs review");
                else if(run.sendQueue.isPaused())activity=companionText("● Очередь на паузе","● Paused");
                else if(dispatchSlots.running(run.id))activity=companionText("● Ева работает","● Running");
                else if(!run.sendQueue.isEmpty())activity=companionText("● В очереди","● Queued");
                else if(run.chatBusy)activity=companionText("● Загрузка","● Loading");
            }
            row.getKey().setTextColor(run!=null&&(run.githubReview||run.sendQueue.isPaused())?0xffffd18c:0xff80dfb4);
            row.getKey().setText(activity);row.getKey().setVisibility(activity.isEmpty()?View.GONE:View.VISIBLE);
        }
        homeBusyState.setText(githubAccountBusy?companionText("Ева работает с GitHub…","Eva is working with GitHub…"):
            companionText("Активных чатов: ","Active chats: ")+dispatchSlots.count()+"/"+ChatDispatchSlots.LIMIT);
        homeBusyState.setVisibility(busy?View.VISIBLE:View.GONE);
    }
    private void setGithubBusy(boolean value){
        githubAccountBusy=value;
        updateHomeAvailability();updateSendAvailability();renderUpdate();
        if(githubDisconnect!=null)githubDisconnect.setEnabled(!value);
        if(!value)startNextMessage();
    }
    private void showHome(){
        closeComposerMenu();closeActivityJournal();
        // The list is a separate surface; keep the current chat and FIFO alive.
        // Other conversations can be inspected without redirecting the live callbacks.
        if(chatPane.getVisibility()==View.VISIBLE){
            rememberDraft();
            android.view.inputmethod.InputMethodManager keyboard=(android.view.inputmethod.InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
            if(keyboard!=null)keyboard.hideSoftInputFromWindow(composer.getWindowToken(),0);
            composer.clearFocus();
        }
        chatPane.setVisibility(View.GONE);homeScroll.setVisibility(View.VISIBLE);homeScroll.requestFocus();updateChatChrome();renderHome();refreshScheduledChatCatalog();
    }
    private void showSelectedChat(){
        activateRuntime();saveChatRoute();
        if(!ChatCatalog.isPersonalChat(catalog.chatId())){expandedProjects.add(catalog.activeProject().id);persistHomeExpansion();recordHomeChat();}
        closeHomeSearch();if(!catalog.scheduledChat(catalog.chatId()))restoreChatAccess();
        updateChatTitles();homeScroll.setVisibility(View.GONE);chatPane.setVisibility(View.VISIBLE);
        deactivateChatInput();updateChatChrome();updateQueueUi(ui);updateExportAvailability();
        if((!ui.historyReady||catalog.scheduledChat(ui.id)||AssistantPrompt.CHAT_ID.equals(ui.id))&&!ui.chatBusy&&!ui.githubReview&&ui.sendQueue.isEmpty()
                &&(!AssistantPrompt.CHAT_ID.equals(ui.id)||!AssistantConversation.state().busy()))refreshChat();
    }
    private String companionText(String ru,String en){return "en".equals(java.util.Locale.getDefault().getLanguage())?en:ru;}
    private void setCompanionMood(String chatId,EvaCompanionState state){
        ChatRuntime run=runtimeIfPresent(chatId);
        if(run==null)return;
        run.companionChatId=chatId;run.companionMood=state;
        if(ui==run){if(evaCompanion!=null)evaCompanion.setCompanionState(state);refreshJournalBubble();}
    }
    private void applyCompanionSettings(){
        if(evaCompanion==null||companionStage==null||chatPane==null)return;
        android.content.SharedPreferences prefs=getPreferences(0);
        float density=getResources().getDisplayMetrics().density;
        int width=Math.round(chatPane.getWidth()/density),height=Math.round(chatPane.getHeight()/density);
        boolean empty=ui.historyReady&&ui.emptyChat!=null;
        boolean enabled=prefs.getBoolean("eva_companion_enabled",true);
        int size=ChatSurfacePresentation.companionSize(width,height,
            prefs.getInt("eva_companion_size",56),empty,imeVisible,
            enabled&&ui.historyReady&&currentPage==0&&chatPane.getVisibility()==View.VISIBLE);
        if(size>0){
            LinearLayout.LayoutParams params=(LinearLayout.LayoutParams)evaCompanion.getLayoutParams();
            int w=dp(size),h=dp(Math.round(size*7f/6f));
            if(params.width!=w||params.height!=h){
                params.width=w;params.height=h;evaCompanion.setLayoutParams(params);
            }
        }
        int visibility=size>0?View.VISIBLE:View.GONE;
        if(evaCompanion.getVisibility()!=visibility)evaCompanion.setVisibility(visibility);
        evaCompanion.configure(prefs.getInt("eva_companion_motion",50)/100f,enabled&&size>0);
        refreshJournalBubble();
    }
    private void refreshJournalBubble(){
        if(companionStage==null||companionSpeech==null||evaCompanion==null)return;
        boolean inChat=catalog!=null&&chatPane!=null&&currentPage==0&&chatPane.getVisibility()==View.VISIBLE;
        boolean working=ChatSurfacePresentation.showActivityBubble(inChat,ui.activeJournal!=null,
            catalog!=null&&java.util.Objects.equals(catalog.chatId(),ui.companionChatId));
        if(working){
            boolean en="en".equals(java.util.Locale.getDefault().getLanguage());
            String action=en?ui.companionMood.label(true):ui.activeJournal.currentAction();
            String text=action+(openJournal==ui.activeJournal?"  ▴":"  ›");
            if(!text.contentEquals(companionSpeech.getText()))companionSpeech.setText(text);
            companionSpeech.setContentDescription(companionText("Ход выполнения: ","Task activity: ")+action);
        }
        companionSpeech.setVisibility(working?View.VISIBLE:View.GONE);
        int visibility=ChatSurfacePresentation.showCompanionStage(inChat,evaCompanion.getVisibility()==View.VISIBLE,working)?View.VISIBLE:View.GONE;
        if(companionStage.getVisibility()!=visibility)companionStage.setVisibility(visibility);
    }
    private void resetJournals(){
        closeActivityJournal();
        ui.activeJournal=null;ui.lastJournal=null;ui.turnJournals.clear();ui.messageJournals.clear();refreshJournalBubble();
    }
    private void rememberJournal(String turn,ChatActivityPanel panel){rememberJournal(ui,turn,panel);}
    private void rememberJournal(ChatRuntime run,String turn,ChatActivityPanel panel){
        if(!turn.isEmpty())run.turnJournals.put(turn,panel);
        run.lastJournal=panel;
    }
    private void showActivityJournal(ChatActivityPanel panel){
        if(panel==null||journalBox==null||journalScroll==null||isFinishing()||isDestroyed()||currentPage!=0||chatPane.getVisibility()!=View.VISIBLE)return;
        if(openJournal==panel){closeActivityJournal();return;}
        closeActivityJournal();
        if(panel.getParent()!=null)return;
        openJournal=panel;journalScroll.addView(panel,new ScrollView.LayoutParams(-1,-2));
        journalBox.setVisibility(View.VISIBLE);journalScroll.scrollTo(0,0);refreshJournalBubble();
    }
    private void closeActivityJournal(){
        openJournal=null;
        if(journalScroll!=null)journalScroll.removeAllViews();
        if(journalBox!=null)journalBox.setVisibility(View.GONE);
        refreshJournalBubble();
    }
    private void buildCompanionSettings(LinearLayout parent){
        LinearLayout panel=section(parent,companionText("Живая Ева","Live Eva"),2);
        android.content.SharedPreferences prefs=getPreferences(0);
        android.widget.Switch enabled=new android.widget.Switch(this);
        enabled.setText(companionText("Показывать Еву","Show Eva"));enabled.setChecked(prefs.getBoolean("eva_companion_enabled",true));panel.addView(enabled);
        panel.addView(label(companionText("Размер персонажа","Character size"),13,MUTED));
        android.widget.SeekBar size=new android.widget.SeekBar(this);size.setMax(40);size.setProgress(Math.min(40,Math.max(0,prefs.getInt("eva_companion_size",56)-44)));panel.addView(size);
        panel.addView(label(companionText("Интенсивность движения","Motion intensity"),13,MUTED));
        android.widget.SeekBar motion=new android.widget.SeekBar(this);motion.setMax(100);motion.setProgress(Math.max(0,Math.min(100,prefs.getInt("eva_companion_motion",50))));panel.addView(motion);
        Runnable visibility=()->{size.setEnabled(enabled.isChecked());motion.setEnabled(enabled.isChecked());applyCompanionSettings();};
        enabled.setOnCheckedChangeListener((v,on)->{prefs.edit().putBoolean("eva_companion_enabled",on).apply();visibility.run();});
        size.setOnSeekBarChangeListener(new android.widget.SeekBar.OnSeekBarChangeListener(){
            @Override public void onProgressChanged(android.widget.SeekBar bar,int progress,boolean user){if(user){prefs.edit().putInt("eva_companion_size",44+progress).apply();applyCompanionSettings();}}
            @Override public void onStartTrackingTouch(android.widget.SeekBar bar){}
            @Override public void onStopTrackingTouch(android.widget.SeekBar bar){}
        });
        motion.setOnSeekBarChangeListener(new android.widget.SeekBar.OnSeekBarChangeListener(){
            @Override public void onProgressChanged(android.widget.SeekBar bar,int progress,boolean user){if(user){prefs.edit().putInt("eva_companion_motion",progress).apply();applyCompanionSettings();}}
            @Override public void onStartTrackingTouch(android.widget.SeekBar bar){}
            @Override public void onStopTrackingTouch(android.widget.SeekBar bar){}
        });
        visibility.run();styleSection(panel);foldSection(panel,false);
    }

    private void buildNotificationSettings(LinearLayout parent){
        LinearLayout panel=section(parent,companionText("Звук","Sound"),2);
        android.widget.Switch enabled=new android.widget.Switch(this);
        enabled.setText(companionText("Звуковые уведомления","Notification sounds"));
        enabled.setChecked(EvaTaskNotice.soundsEnabled(getApplicationContext()));
        panel.addView(enabled);
        enabled.setOnCheckedChangeListener((v,on)->EvaTaskNotice.setSoundsEnabled(getApplicationContext(),on));
        panel.addView(label(companionText(
            "Готовый ответ, ошибка и запрос подтверждения. Выключено — прежний тихий канал. Громкость, звук и разрешения определяются настройками Android.",
            "Final reply, error and approval request. Off uses the existing quiet channel. Volume, sound and permissions follow Android settings."),12,MUTED));
        Button system=action(companionText("Настройки уведомлений Android","Android notification settings"));
        panel.addView(system);system.setOnClickListener(v->requestTaskNotices(true));
        styleSection(panel);foldSection(panel,false);
    }

    private boolean hasAttachmentDraft(){
        return attachmentDrafts!=null&&catalog!=null&&(attachmentDrafts.has(catalog.chatId())||hasImageDraft(catalog.chatId()));
    }
    private void updateAttachmentAvailability(){
        if(attachmentButton==null||attachmentDrafts==null||imageDrafts==null||catalog==null)return;
        String id=catalog.chatId();
        attachmentButton.setEnabled(id!=null&&!id.isEmpty()&&!deletingChats.contains(id)&&attachmentPickerChat.isEmpty()
            &&attachmentReadingChat.isEmpty()&&!imageDrafts.isImporting(id));
    }
    private ChatImageDrafts.Image imageDraft(String chat){
        if(imageDrafts==null||chat==null||chat.isEmpty())return null;
        if(imageDrafts.isImporting(chat)){
            if(attachmentRows!=null&&importPollScheduled.add(chat))attachmentRows.postDelayed(()->{importPollScheduled.remove(chat);if(!isDestroyed()&&chat.equals(catalog.chatId()))refreshAttachmentDraft();},500);
            return null;
        }
        if(loadedImageDrafts.add(chat)){
            try{ChatImageDrafts.Image image=imageDrafts.draft(chat);if(image!=null)imageDraftCache.put(chat,image);}
            catch(IOException error){brokenImageDrafts.add(chat);}
        }
        return imageDraftCache.get(chat);
    }
    private boolean hasImageDraft(String chat){return imageDraft(chat)!=null||brokenImageDrafts.contains(chat);}
    private boolean imageRouteSupported(RouterProvider route,String model){
        return route==visionCatalogProvider&&modelCatalogLoaded&&modelCatalogError.isEmpty()&&visionModels.contains(model);
    }
    private void showAttachmentChoices(){
        if(catalog==null||ui==null||!ui.id.equals(catalog.chatId())||ui.id.isEmpty())return;
        EvaPopupMenu menu=new EvaPopupMenu(attachmentButton);
        menu.getMenu().add(0,1,0,companionText("Камера","Camera"));
        menu.getMenu().add(0,2,1,companionText("Фото","Photos"));
        menu.getMenu().add(0,3,2,companionText("Файлы","Files"));
        menu.setOnMenuItemClickListener(row->{if(row.getItemId()==3)chooseAttachmentDocuments();else chooseChatImage(row.getItemId()==1);return true;});
        menu.show();
    }
    private void chooseChatImage(boolean camera){
        if(imageDrafts==null||!ui.id.equals(catalog.chatId())||ui.id.isEmpty()||deletingChats.contains(ui.id)
            ||!attachmentPickerChat.isEmpty()||!attachmentReadingChat.isEmpty())return;
        if(imageDrafts.isImporting(ui.id)||(camera&&imageDrafts.anyImporting()))return;
        if(hasImageDraft(ui.id)){Toast.makeText(this,companionText("Удалите текущее фото перед выбором нового.","Remove the current photo first."),Toast.LENGTH_SHORT).show();return;}
        if(camera&&checkSelfPermission(android.Manifest.permission.CAMERA)!=android.content.pm.PackageManager.PERMISSION_GRANTED){
            cameraPermissionChat=ui.id;requestPermissions(new String[]{android.Manifest.permission.CAMERA},ATTACH_CAMERA_PERMISSION);return;
        }
        closeComposerMenu();
        Intent intent;
        if(camera){
            try{cameraCaptureUri=ChatImageCameraProvider.prepare(this);}catch(IOException error){Toast.makeText(this,companionText("Не удалось подготовить камеру.","Could not prepare camera."),Toast.LENGTH_LONG).show();return;}
            intent=new Intent(android.provider.MediaStore.ACTION_IMAGE_CAPTURE);
            intent.putExtra(android.provider.MediaStore.EXTRA_OUTPUT,cameraCaptureUri);
            intent.setClipData(android.content.ClipData.newRawUri("Eva photo",cameraCaptureUri));
            intent.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION|Intent.FLAG_GRANT_READ_URI_PERMISSION);
        }
        else if(android.os.Build.VERSION.SDK_INT>=33){intent=new Intent("android.provider.action.PICK_IMAGES");intent.setType("image/*");}
        else {intent=new Intent(Intent.ACTION_OPEN_DOCUMENT);intent.addCategory(Intent.CATEGORY_OPENABLE);intent.setType("image/*");}
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        attachmentPickerChat=ui.id;attachmentPickerType=camera?ATTACH_CAMERA_REQUEST:ATTACH_PHOTO_REQUEST;updateAttachmentAvailability();
        try{startActivityForResult(intent,attachmentPickerType);}
        catch(android.content.ActivityNotFoundException|SecurityException error){
            if(cameraCaptureUri!=null){ChatImageCameraProvider.cleanup(this,cameraCaptureUri);cameraCaptureUri=null;}
            if(!camera&&android.os.Build.VERSION.SDK_INT>=33){
                Intent fallback=new Intent(Intent.ACTION_OPEN_DOCUMENT);fallback.addCategory(Intent.CATEGORY_OPENABLE);fallback.setType("image/*");fallback.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                try{startActivityForResult(fallback,ATTACH_PHOTO_REQUEST);return;}catch(android.content.ActivityNotFoundException|SecurityException ignored){}
            }
            attachmentPickerChat="";attachmentPickerType=0;updateAttachmentAvailability();
            Toast.makeText(this,companionText("Не удалось открыть фото или камеру.","Could not open photo or camera picker."),Toast.LENGTH_LONG).show();
        }
    }
    private void receiveChatImage(boolean camera,int resultCode,Intent data){
        if(attachmentPickerType!=(camera?ATTACH_CAMERA_REQUEST:ATTACH_PHOTO_REQUEST))return;
        final String chat=attachmentPickerChat;attachmentPickerChat="";attachmentPickerType=0;
        final Uri capture=camera?cameraCaptureUri:null;
        if(camera)cameraCaptureUri=null;
        if(capture!=null)ChatImageCameraProvider.revoke(this,capture);
        if(resultCode!=RESULT_OK||(!camera&&data==null)||(camera&&capture==null)||chat.isEmpty()||!catalog.hasChat(chat)||deletingChats.contains(chat)){
            if(capture!=null)ChatImageCameraProvider.cleanup(this,capture);
            updateAttachmentAvailability();return;
        }
        final Uri uri=camera?capture:data.getData();
        try{imageDrafts.beginImport(chat);}catch(IOException error){
            if(capture!=null)ChatImageCameraProvider.cleanup(this,capture);
            Toast.makeText(this,companionText("Не удалось сохранить фото.","Could not save photo."),Toast.LENGTH_LONG).show();updateAttachmentAvailability();return;
        }
        attachmentReadingChat=chat;updateSendAvailability();
        new Thread(()->{
            ChatImageDrafts.Image selected=null;
            try{
                selected=imageDrafts.normalize(getContentResolver(),uri);
                imageDrafts.saveDraft(chat,selected);
            }catch(IOException|RuntimeException error){selected=null;}
            finally{try{if(capture!=null)ChatImageCameraProvider.cleanup(this,capture);}finally{imageDrafts.endImport(chat,selected!=null);}}
            final ChatImageDrafts.Image image=selected;
            runOnUiThread(()->{
                if(isDestroyed())return;attachmentReadingChat="";
                loadedImageDrafts.add(chat);
                if(catalog.hasChat(chat)&&!deletingChats.contains(chat)&&image!=null){imageDraftCache.put(chat,image);brokenImageDrafts.remove(chat);}
                else if(image==null){brokenImageDrafts.add(chat);Toast.makeText(this,companionText("Фото не удалось подготовить.","Could not prepare photo."),Toast.LENGTH_LONG).show();}
                else {try{imageDrafts.clearDraft(chat);}catch(IOException ignored){}}
                refreshAttachmentDraft();updateSendAvailability();
            });
        }).start();
    }
    private void refreshAttachmentDraft(){
        if(attachmentRows==null||attachmentDrafts==null||catalog==null)return;
        final String chat=catalog.chatId();
        List<ChatAttachmentDrafts.FileData> files=attachmentDrafts.get(chat);
        attachmentRows.removeAllViews();
        for(int i=0;i<files.size();i++){
            final int index=i;
            ChatAttachmentDrafts.FileData file=files.get(i);
            LinearLayout chip=new LinearLayout(this);chip.setGravity(Gravity.CENTER_VERTICAL);
            chip.setPadding(dp(8),0,0,0);chip.setBackground(rounded(SURFACE,BORDER,CONTROL_RADIUS));
            TextView title=label(file.name+" · "+file.bytes+" B",12,TEXT);
            title.setSingleLine(true);title.setEllipsize(android.text.TextUtils.TruncateAt.END);title.setMaxWidth(dp(156));
            title.setContentDescription(file.name+", "+file.bytes+" "+companionText("байт","bytes"));
            chip.addView(title,new LinearLayout.LayoutParams(-2,-2));
            Button remove=iconAction("×",companionText("Удалить вложение ","Remove attachment ")+file.name);
            chip.addView(remove,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
            remove.setOnClickListener(v->{
                if(!chat.equals(catalog.chatId()))return;
                if(!attachmentDrafts.remove(chat,index))Toast.makeText(this,attachmentError(ChatAttachmentDrafts.Rejection.STORAGE),Toast.LENGTH_LONG).show();
                refreshAttachmentDraft();renderHome();
            });
            LinearLayout.LayoutParams cp=new LinearLayout.LayoutParams(-2,-2);cp.setMarginEnd(dp(SMALL_SPACE));
            attachmentRows.addView(chip,cp);
        }
        if(hasImageDraft(chat)){
            ChatImageDrafts.Image image=imageDraft(chat);
            LinearLayout chip=new LinearLayout(this);chip.setGravity(Gravity.CENTER_VERTICAL);chip.setBackground(rounded(SURFACE,BORDER,CONTROL_RADIUS));chip.setPadding(dp(6),dp(3),dp(3),dp(3));
            if(image!=null){
                android.graphics.BitmapFactory.Options options=new android.graphics.BitmapFactory.Options();options.inSampleSize=8;
                android.graphics.Bitmap bitmap=android.graphics.BitmapFactory.decodeByteArray(image.jpeg,0,image.jpeg.length,options);
                android.widget.ImageView preview=new android.widget.ImageView(this);preview.setImageBitmap(bitmap);preview.setScaleType(android.widget.ImageView.ScaleType.CENTER_CROP);preview.setContentDescription(companionText("Выбранное фото","Selected photo"));
                chip.addView(preview,new LinearLayout.LayoutParams(dp(40),dp(40)));
                preview.setOnClickListener(v->{
                    if(!chat.equals(catalog.chatId()))return;
                    android.graphics.BitmapFactory.Options reviewOptions=new android.graphics.BitmapFactory.Options();reviewOptions.inSampleSize=2;
                    android.widget.ImageView review=new android.widget.ImageView(this);review.setAdjustViewBounds(true);review.setMaxHeight(dp(420));review.setScaleType(android.widget.ImageView.ScaleType.FIT_CENTER);
                    review.setImageBitmap(android.graphics.BitmapFactory.decodeByteArray(image.jpeg,0,image.jpeg.length,reviewOptions));
                    new EvaDialogBuilder().setTitle(companionText("Фото · анализ без инструментов","Photo · analysis without tools")).setView(review).setPositiveButton(companionText("Закрыть","Close"),null).show();
                });
            }
            chip.addView(label(image==null?companionText("Фото недоступно","Photo unavailable"):companionText("Фото · без инструментов","Photo · no tools"),12,TEXT));
            Button remove=iconAction("×",companionText("Удалить фото","Remove photo"));chip.addView(remove,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
            remove.setOnClickListener(v->{if(chat.equals(catalog.chatId())){try{imageDrafts.clearDraft(chat);}catch(IOException error){return;}imageDraftCache.remove(chat);brokenImageDrafts.remove(chat);refreshAttachmentDraft();}});
            attachmentRows.addView(chip,new LinearLayout.LayoutParams(-2,-2));
        }
        attachmentScroll.setVisibility(files.isEmpty()&&!hasImageDraft(chat)?View.GONE:View.VISIBLE);
        updateSendAvailability();
    }
    private void chooseAttachmentDocuments(){
        if(attachmentDrafts==null||ui==null||!ui.id.equals(catalog.chatId())||ui.id.isEmpty()
            ||deletingChats.contains(ui.id)||!attachmentPickerChat.isEmpty()||!attachmentReadingChat.isEmpty()
            ||imageDrafts.isImporting(ui.id)||attachmentDrafts.get(ui.id).size()>=ChatAttachmentDrafts.MAX_FILES)return;
        closeComposerMenu();
        Intent intent=new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("*/*");intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE,true);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        attachmentPickerChat=ui.id;attachmentPickerType=ATTACH_DOCUMENT_REQUEST;
        updateAttachmentAvailability();
        try{startActivityForResult(intent,ATTACH_DOCUMENT_REQUEST);}
        catch(android.content.ActivityNotFoundException|SecurityException error){
            attachmentPickerChat="";attachmentPickerType=0;updateAttachmentAvailability();
            Toast.makeText(this,companionText("Не удалось открыть выбор файлов","Could not open the file picker"),Toast.LENGTH_LONG).show();
        }
    }
    private String attachmentError(ChatAttachmentDrafts.Rejection reason){
        switch(reason){
            case UNSUPPORTED:return companionText("Поддерживаются только текстовые файлы, код, JSON, CSV и Markdown. PDF, изображения и другие бинарные файлы пока недоступны.","Only text files, code, JSON, CSV and Markdown are supported. PDF, images and other binary files are not yet supported.");
            case INVALID_TEXT:return companionText("Файл не является корректным текстом UTF-8.","The file is not valid UTF-8 text.");
            case TOO_LARGE:return companionText("Файл или сообщение слишком большое. Лимит файла 8 000 байт, сообщения 16 000 байт.","File or message is too large. File limit: 8,000 bytes; message limit: 16,000 bytes.");
            case LIMIT:return companionText("Не более 3 файлов и 12 000 байт цитируемых вложений.","Up to 3 files and 12,000 bytes of quoted attachments.");
            case DUPLICATE:return companionText("Такой файл уже прикреплён.","This file is already attached.");
            default:return companionText("Не удалось сохранить вложение в черновике.","Could not save the attachment in the draft.");
        }
    }
    private ChatAttachmentDrafts.FileData readAttachmentDocument(Uri uri)throws IOException{
        if(uri==null||!"content".equals(uri.getScheme()))throw new ChatAttachmentDrafts.AttachmentException(ChatAttachmentDrafts.Rejection.UNSUPPORTED);
        String name="";long size=-1;
        try(android.database.Cursor cursor=getContentResolver().query(uri,
                new String[]{android.provider.OpenableColumns.DISPLAY_NAME,android.provider.OpenableColumns.SIZE},null,null,null)){
            if(cursor!=null&&cursor.moveToFirst()){
                int nameColumn=cursor.getColumnIndex(android.provider.OpenableColumns.DISPLAY_NAME);
                int sizeColumn=cursor.getColumnIndex(android.provider.OpenableColumns.SIZE);
                if(nameColumn>=0&&!cursor.isNull(nameColumn))name=cursor.getString(nameColumn);
                if(sizeColumn>=0&&!cursor.isNull(sizeColumn))size=cursor.getLong(sizeColumn);
            }
        }
        String mime=getContentResolver().getType(uri);
        if(!ChatAttachmentDrafts.supported(name,mime))throw new ChatAttachmentDrafts.AttachmentException(ChatAttachmentDrafts.Rejection.UNSUPPORTED);
        if(size>ChatAttachmentDrafts.MAX_FILE_BYTES)throw new ChatAttachmentDrafts.AttachmentException(ChatAttachmentDrafts.Rejection.TOO_LARGE);
        try(InputStream input=getContentResolver().openInputStream(uri)){return ChatAttachmentDrafts.read(name,mime,input);}
    }
    private void receiveAttachmentDocuments(int resultCode,Intent data){
        if(attachmentPickerType!=ATTACH_DOCUMENT_REQUEST)return;
        final String chat=attachmentPickerChat;attachmentPickerChat="";attachmentPickerType=0;
        if(resultCode!=RESULT_OK||data==null||chat.isEmpty()||!catalog.hasChat(chat)||deletingChats.contains(chat)){
            updateSendAvailability();return;
        }
        ArrayList<Uri> uris=new ArrayList<>();
        android.content.ClipData clip=data.getClipData();
        int remaining=Math.max(0,ChatAttachmentDrafts.MAX_FILES-attachmentDrafts.get(chat).size());
        int selected=clip==null?(data.getData()==null?0:1):clip.getItemCount();
        if(clip!=null){
            for(int i=0;i<Math.min(clip.getItemCount(),remaining);i++){
                Uri uri=clip.getItemAt(i).getUri();if(uri!=null)uris.add(uri);
            }
        }else if(data.getData()!=null&&remaining>0)uris.add(data.getData());
        if(uris.isEmpty()){
            if(selected>0)Toast.makeText(this,attachmentError(ChatAttachmentDrafts.Rejection.LIMIT),Toast.LENGTH_LONG).show();
            updateSendAvailability();return;
        }
        attachmentReadingChat=chat;updateSendAvailability();
        Toast.makeText(this,companionText("Читаю выбранные текстовые файлы…","Reading selected text files…"),Toast.LENGTH_SHORT).show();
        new Thread(()->{
            ArrayList<ChatAttachmentDrafts.FileData> loaded=new ArrayList<>();
            java.util.LinkedHashSet<ChatAttachmentDrafts.Rejection> failures=new java.util.LinkedHashSet<>();
            if(selected>uris.size())failures.add(ChatAttachmentDrafts.Rejection.LIMIT);
            boolean ioError=false;
            for(Uri uri:uris){
                try{loaded.add(readAttachmentDocument(uri));}
                catch(ChatAttachmentDrafts.AttachmentException error){failures.add(error.reason);}
                catch(IOException|RuntimeException error){ioError=true;}
            }
            final boolean unreadable=ioError;
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing())return;
                attachmentReadingChat="";
                if(!catalog.hasChat(chat)||deletingChats.contains(chat)){updateSendAvailability();return;}
                int accepted=0;
                for(ChatAttachmentDrafts.FileData file:loaded){
                    try{attachmentDrafts.add(chat,file);accepted++;}
                    catch(ChatAttachmentDrafts.AttachmentException error){failures.add(error.reason);}
                }
                if(chat.equals(catalog.chatId()))refreshAttachmentDraft();else updateSendAvailability();
                renderHome();
                StringBuilder notice=new StringBuilder();
                if(accepted>0)notice.append(companionText("Прикреплено: ","Attached: ")).append(accepted);
                for(ChatAttachmentDrafts.Rejection failure:failures){if(notice.length()>0)notice.append('\n');notice.append(attachmentError(failure));}
                if(unreadable){if(notice.length()>0)notice.append('\n');notice.append(companionText("Не удалось прочитать один из файлов.","One or more files could not be read."));}
                if(notice.length()>0)Toast.makeText(this,notice.toString(),Toast.LENGTH_LONG).show();
            });
        },"eva-read-attachment").start();
    }

    private void updateChatTitles(){
        ChatCatalog.Item project=catalog.activeProject();
        boolean personal=ChatCatalog.isPersonalChat(catalog.chatId());
        projectTitle.setText(personal?companionText("Постоянная беседа без проекта","Permanent conversation without a project"):project.repository.isEmpty()?catalog.projectName()+" · без GitHub":project.repository+" / "+project.branch);
        chatTitle.setText(personal?companionText(ChatCatalog.PERSONAL_CHAT_TITLE,"Eva personal chat"):catalog.chatName());
        composer.setHint(personal?companionText("Напиши Еве…","Message Eva…"):companionText("Сообщение Еве","Message Eva"));
        composerAccess.setVisibility(personal?View.GONE:View.VISIBLE);
        if(hiveProjects!=null)hiveProjects.setText("Локальные проекты: "+catalog.projects().size());
    }
    private void setChatBusy(boolean value){ui.chatBusy=value;updateHomeAvailability();updateSendAvailability();renderUpdate();refreshEvaNavigation();syncChatLiteRouterQuota();}
    private boolean showStop(){
        return ChatSendQueue.showStop(ui.activeTurn,catalog.chatId(),hasAttachmentDraft()?"attachment":composer.getText());
    }
    private void updateSendAvailability(){
        if(send==null||composer==null||imageDrafts==null)return;
        updateAttachmentAvailability();updateExportAvailability();
        boolean stop=showStop();
        if(sendShowsStop!=stop){
            sendShowsStop=stop;
            if(stop){
                styleStopButton(send);send.setText("");
            }else{
                stylePrimaryButton(send);send.setText("↑");
            }
            send.setPadding(0,0,0,0);send.setTextSize(24);send.setGravity(Gravity.CENTER);
        }
        send.setContentDescription(stop?(ui.stopRequested?"Останавливаю задачу":"Остановить задачу"):"Отправить сообщение");
        if(stop){send.setEnabled(!ui.stopRequested);return;}
        send.setEnabled(!catalog.scheduledChat(ui.id)&&!ui.id.isEmpty()&&ui.id.equals(catalog.chatId())&&ui.historyReady&&tlsVerifierReady&&!ui.githubReview&&!githubAccountBusy&&!deletingChats.contains(catalog.chatId())&&!ui.sendQueue.isFull()&&!attachmentReadingChat.equals(ui.id)&&!imageDrafts.isImporting(ui.id)&&(!composer.getText().toString().trim().isEmpty()||hasAttachmentDraft()));
    }
    private void scrollToLatest(){
        final ChatRuntime run=ui;
        messageScroll.post(()->{if(ui!=run)return;messageScroll.scrollTo(0,Math.max(0,run.messages.getHeight()-messageScroll.getHeight()));refreshJumpToLatest();});
    }
    private void refreshJumpToLatest(){
        if(jumpToLatest==null||messageScroll==null||ui.messages==null)return;
        int remaining=Math.max(0,ui.messages.getHeight()-messageScroll.getHeight()-messageScroll.getScrollY());
        boolean visible=ChatSurfacePresentation.showJump(openMenu!=ComposerMenu.NONE,remaining,dp(64));
        jumpToLatest.setVisibility(visible?View.VISIBLE:View.GONE);
    }
    private void askName(String title,java.util.function.Consumer<String> save){askName(title,"","Создать",save);}
    private void askName(String title,String initial,String positive,java.util.function.Consumer<String> save){
        askName(title,initial,positive,()->!anyChatWork()&&!githubAccountBusy,save);
    }
    private void askName(String title,String initial,String positive,java.util.function.BooleanSupplier available,java.util.function.Consumer<String> save){
        EditText name=new EditText(this);name.setSingleLine(true);name.setHint("Название");name.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(80)});
        name.setText(initial);name.setSelection(0,name.length());
        EvaDialog dialog=new EvaDialogBuilder().setTitle(title).setView(name).setNegativeButton("Отмена",null).setPositiveButton(positive,null).create();
        dialog.setOnShowListener(d->dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).setOnClickListener(v->{String value=name.getText().toString().trim();if(value.isEmpty()){name.setError("Введите название");return;}if(!available.getAsBoolean())return;save.accept(value);dialog.dismiss();}));dialog.show();
    }
    private void refreshChat(){refreshChat(false);}
    private void refreshChat(boolean scheduledPoll){
        if(ui.githubReview||!ui.sendQueue.isEmpty()||ui.chatBusy||ui.historyLoading)return;
        final boolean managed=catalog.scheduledChat(ui.id);
        final boolean quiet=scheduledPoll&&managed&&ui.id.equals(ui.renderedChatId)&&ui.messages.getChildCount()>0;
        updateChatTitles();ui.historyLoading=true;
        if(!quiet){ui.historyReady=false;applyCompanionSettings();setChatBusy(true);}
        final ChatRuntime run=ui;
        final String id=run.id;final int generation=++run.historyGeneration;
        if(!id.equals(ui.renderedChatId)){resetJournals();ui.messages.removeAllViews();ui.resumeCard=null;ui.interruptedRecovery=null;ui.emptyChat=null;ui.renderedChatId=id;}
        if(!quiet){chatStatus.setVisibility(View.VISIBLE);chatStatus.setText("Загрузка истории…");}
        new Thread(()->{
            String result;byte[] digest=null;try{
                result=NativeBridge.history(getFilesDir().getAbsolutePath(),id,new JSONArray(pendingDrafts.ids(id)).toString());
                if(managed&&result!=null&&result.startsWith("OK\n"))
                    digest=java.security.MessageDigest.getInstance("SHA-256").digest(result.getBytes(java.nio.charset.StandardCharsets.UTF_8));
            }catch(Exception|LinkageError e){result=null;}
            final String reply=result;final byte[] historyDigest=digest;
            runOnUiThread(()->{
                if(isDestroyed()||generation!=run.historyGeneration)return;
                run.historyLoading=false;
                if(ui!=run||(quiet&&(!updateForeground||currentPage!=0||chatPane.getVisibility()!=View.VISIBLE))){run.historyReady=false;run.chatBusy=false;updateHomeAvailability();return;}
                try{
                    if(reply==null||!reply.startsWith("OK\n"))throw new IOException();
                    HiveTaskHistory.HistoryReuse reuse=HiveTaskHistory.historyReuse(quiet,run.historyReady,
                        historyDigest!=null&&java.util.Arrays.equals(historyDigest,run.scheduledHistoryDigest),run.scheduledAnchor);
                    if(reuse==HiveTaskHistory.HistoryReuse.OPEN_ANCHOR){finishScheduledHistoryScroll(run,"",0);return;}
                    if(reuse==HiveTaskHistory.HistoryReuse.KEEP)return;
                    JSONArray rows=new JSONArray(reply.substring(3));
                    boolean hasSavedPlan=false;
                    HashSet<String> acceptedPending=new HashSet<>();boolean reconciled=false;
                    for(int i=0;i<rows.length();i++){
                        JSONObject row=rows.getJSONObject(i);
                        if("resume".equals(row.optString("role")))hasSavedPlan=true;
                        if("pending_accepted".equals(row.optString("role"))){
                            JSONArray accepted=row.getJSONArray("data");
                            for(int k=0;k<accepted.length();k++)acceptedPending.add(accepted.getString(k));
                            reconciled=true;
                        }
                    }
                    if(!reconciled)throw new IOException("Missing pending reconciliation");
                    List<ChatPendingDrafts.Entry> recovered=pendingDrafts.reconcile(id,acceptedPending);
                    if(ui.sendQueue.isEmpty()&&ui.activeTurn==null&&!EvaBackgroundService.hasWork()){
                        java.util.List<String> keepImageTurns=new java.util.ArrayList<>();
                        for(ChatPendingDrafts.Entry entry:recovered)if(!entry.imageDigest.isEmpty())keepImageTurns.add(entry.turn);
                        try{imageDrafts.reconcileChat(id,keepImageTurns);}catch(IOException ignored){}
                    }
                    // Re-evaluate the viewport immediately before replacing rows:
                    // the person may have scrolled during the asynchronous read.
                    String visibleTurn="",journalTurn="";int visibleOffset=0,journalOffset=0;
                    if(quiet&&openJournal!=null){
                        for(java.util.Map.Entry<String,ChatActivityPanel> entry:run.turnJournals.entrySet())
                            if(entry.getValue()==openJournal){journalTurn=entry.getKey();break;}
                        int remaining=Math.max(0,openJournal.getHeight()-journalScroll.getHeight()-journalScroll.getScrollY());
                        journalOffset=remaining>dp(64)?journalScroll.getScrollY():-1;
                    }
                    if(quiet&&run.scheduledAnchor.isEmpty()){
                        int remaining=Math.max(0,run.messages.getHeight()-messageScroll.getHeight()-messageScroll.getScrollY());
                        run.scheduledHistoryScroll=remaining>dp(64)?messageScroll.getScrollY():-1;
                        if(run.scheduledHistoryScroll>=0){
                            int best=Integer.MIN_VALUE;
                            for(java.util.Map.Entry<String,View> anchor:run.historyAnchors.entrySet()){
                                int top=anchor.getValue().getTop();
                                if(top<=run.scheduledHistoryScroll&&top>best){best=top;visibleTurn=anchor.getKey();visibleOffset=run.scheduledHistoryScroll-top;}
                            }
                        }
                    }
                    resetJournals();ui.messages.removeAllViews();ui.historyAnchors.clear();ui.resumeCard=null;ui.interruptedRecovery=null;ui.recoveryResumeButton=null;ui.emptyChat=null;
                    for(int i=0;i<rows.length();i++){
                        JSONObject item=rows.getJSONObject(i);
                        if("activity".equals(item.optString("role"))){restoreActivity(item.getJSONObject("data"),hasSavedPlan,item.optString("turn"));continue;}
                        if("github".equals(item.optString("role"))){restoreGithubOutcome(item.getJSONObject("data"),item.optString("turn"));continue;}
                        if("resume".equals(item.optString("role"))){if(!catalog.scheduledChat(id)){JSONObject plan=item.getJSONObject("data");showResumeCard(id,plan.optString("repository"),plan.optString("branch"));}continue;}
                        Object body=item.opt("content");
                        if(body instanceof String&&!((String)body).isEmpty()){
                            boolean user=item.optString("role").equalsIgnoreCase("user");
                            if(user)nameChatFromPrompt(id,(String)body);
                            TextView bubble=addBubble(ui.messages,user?(item.optBoolean("image_attached")?companionText("Фото","Photo")+" · ":"")+displayPrompt((String)body):(String)body,user);
                            String observedTurn=item.optString("turn","");
                            if(HiveTaskHistory.validTurnId(observedTurn))ui.historyAnchors.putIfAbsent(observedTurn,bubble);
                            ChatActivityPanel journal=ui.turnJournals.get(observedTurn);
                            if(!user&&journal!=null)ui.messageJournals.put(bubble,journal);
                            if(!user&&item.optBoolean("project_draft_ready",false))addPersonalProjectDraftAction(run,bubble,(String)body);
                        }
                    }
                    if(!catalog.scheduledChat(id))renderRecoveredDrafts(id,recovered);
                    if(ui.messages.getChildCount()==0){
                        ui.emptyChat=label(ChatCatalog.isPersonalChat(id)?companionText("Здесь можно общаться с Евой без проекта. История беседы сохраняется.","Talk to Eva without a project. This conversation keeps its history."):companionText("Начните новый разговор с Евой","Start a new conversation with Eva"),15,MUTED);
                        ui.emptyChat.setGravity(android.view.Gravity.CENTER);ui.emptyChat.setPadding(dp(12),dp(32),dp(12),dp(20));
                        android.graphics.drawable.Drawable emblem=getDrawable(R.drawable.icon_foreground);
                        if(emblem!=null){emblem.setBounds(0,0,dp(64),dp(64));ui.emptyChat.setCompoundDrawables(null,emblem,null,null);ui.emptyChat.setCompoundDrawablePadding(dp(12));}
                        ui.messages.addView(ui.emptyChat);
                    }
                    ui.historyReady=true;applyCompanionSettings();chatStatus.setText(catalog.scheduledChat(id)||tlsVerifierReady?"":tlsVerifierError);chatStatus.setVisibility(chatStatus.length()==0?View.GONE:View.VISIBLE);setChatBusy(false);
                    if(managed)run.scheduledHistoryDigest=historyDigest;
                    finishScheduledHistoryScroll(run,visibleTurn,visibleOffset);
                    ChatActivityPanel restoredJournal=run.turnJournals.get(journalTurn);
                    if(restoredJournal!=null){
                        showActivityJournal(restoredJournal);final int restoredOffset=journalOffset;
                        journalScroll.post(()->{if(ui==run&&openJournal==restoredJournal)journalScroll.scrollTo(0,restoredOffset<0?restoredJournal.getHeight():restoredOffset);});
                    }
                }catch(Exception e){
                    ui.historyReady=false;
                    chatStatus.setText(quiet?lr("Не удалось обновить историю · нажмите для повтора","Could not refresh history · tap to retry"):"История пока недоступна · нажмите для повтора");chatStatus.setVisibility(View.VISIBLE);setChatBusy(false);
                }
            });
        }).start();
    }
    private void finishScheduledHistoryScroll(ChatRuntime run,String visibleTurn,int visibleOffset){
        final String anchor=run.scheduledAnchor;run.scheduledAnchor="";
        final int preserved=run.scheduledHistoryScroll;run.scheduledHistoryScroll=-1;
        View target=anchor.isEmpty()?null:run.historyAnchors.get(anchor);
        if(target!=null){
            messageScroll.post(()->{if(ui!=run||currentPage!=0||chatPane.getVisibility()!=View.VISIBLE||!run.scheduledAnchor.isEmpty()||target.getParent()!=run.messages)return;messageScroll.scrollTo(0,Math.max(0,target.getTop()-dp(8)));refreshJumpToLatest();});
        }else if(!anchor.isEmpty()){
            // Older turns may fall outside the existing bounded chat projection.
            // Never substitute another turn or pretend an exact anchor opened.
            chatStatus.setText(lr("Этот запуск не найден в последних 40 сообщениях. Вся сохранённая история доступна в экспорте чата.","This run is not in the latest 40 messages. All retained history is available in chat export."));
            chatStatus.setVisibility(View.VISIBLE);scrollToLatest();
        }else if(preserved>=0){
            View preservedTurn=run.historyAnchors.get(visibleTurn);
            messageScroll.post(()->{if(ui==run){int y=preservedTurn!=null&&preservedTurn.getParent()==run.messages?preservedTurn.getTop()+visibleOffset:preserved;messageScroll.scrollTo(0,Math.max(0,y));refreshJumpToLatest();}});
        }else scrollToLatest();
    }
    private void renderRecoveredDrafts(String chat,List<ChatPendingDrafts.Entry> recovered){
        ui.recoveredCards.clear();ui.recoveredQueueHeader=null;ui.recoveredQueueAction=null;
        if(recovered.isEmpty())return;
        LinearLayout header=vertical();ui.recoveredQueueHeader=header;header.setPadding(dp(12),dp(10),dp(12),dp(10));header.setBackground(glass());
        header.addView(heading("Сохранённая очередь",16));
        header.addView(label("Запросы выполнятся по порядку с текущими настройками. Публикация потребует подтверждения.",12,MUTED));
        ui.recoveredQueueAction=action("Восстановить очередь");stylePrimaryButton(ui.recoveredQueueAction);header.addView(ui.recoveredQueueAction);
        ui.recoveredQueueAction.setOnClickListener(v->{
            if(ui.recoveryResumeButton!=null){ui.recoveryResumeButton.performClick();return;}
            if(enqueueRecovered(chat))startNextMessage();
        });
        LinearLayout.LayoutParams headerLp=new LinearLayout.LayoutParams(-1,-2);headerLp.topMargin=dp(8);ui.messages.addView(header,headerLp);
        for(ChatPendingDrafts.Entry entry:recovered){
            LinearLayout card=vertical();card.setPadding(dp(12),dp(8),dp(12),dp(8));card.setBackground(glass());
            card.addView(heading("Неотправленное сообщение",15));
            TextView preview=label((entry.imageDigest.isEmpty()?"":companionText("Фото","Photo")+" · ")+entry.prompt,14,0xffd5e0f5);preview.setMaxLines(3);
            preview.setEllipsize(android.text.TextUtils.TruncateAt.END);card.addView(preview);
            TextView info=label(entry.imageDigest.isEmpty()?"Ева ещё не получила этот запрос. Он не будет отправлен автоматически.":companionText("Фото ещё не отправлено. Для восстановления нужна прежняя модель и сохранённое фото.","Photo has not been sent. Recovery requires the original model and saved photo."),12,MUTED);card.addView(info);
            LinearLayout controls=new LinearLayout(this);controls.setGravity(android.view.Gravity.END|android.view.Gravity.CENTER_VERTICAL);
            ImageButton restore=queueIcon(R.drawable.ic_queue_edit,"Редактировать сообщение",false);
            restore.setEnabled(entry.imageDigest.isEmpty());
            ImageButton discard=queueIcon(R.drawable.ic_queue_cancel,"Удалить сообщение",true);
            controls.addView(restore,new LinearLayout.LayoutParams(dp(48),dp(48)));
            LinearLayout.LayoutParams discardLp=new LinearLayout.LayoutParams(dp(48),dp(48));discardLp.leftMargin=dp(6);controls.addView(discard,discardLp);card.addView(controls);
            restore.setOnClickListener(v->{
                // Recovered entries are unaccepted drafts, separate from the live FIFO.
                if(!ui.historyReady||!chat.equals(catalog.chatId())||card.getParent()!=ui.messages){
                    info.setText("История чата ещё не готова. Повторите попытку.");return;
                }
                if(composer.length()!=0||hasAttachmentDraft()){info.setText("Сначала отправьте или очистите текущий черновик.");return;}
                try{
                    if(!pendingDrafts.moveToDraft(chat,entry.turn))throw new IOException();
                    composer.setText(entry.prompt);composer.setSelection(composer.length());removeRecoveredCard(entry,card);focusQueueDraft();
                }catch(Exception e){info.setText("Не удалось восстановить черновик. Повторите попытку.");}
            });
            discard.setOnClickListener(v->{
                if(!ui.historyReady||!chat.equals(catalog.chatId())||card.getParent()!=ui.messages){
                    info.setText("История чата ещё не готова. Повторите попытку.");return;
                }
                new EvaDialogBuilder().setTitle("Удалить неотправленное сообщение?").setDangerousPositive()
                    .setMessage("Этот запрос ещё не был передан Еве.").setNegativeButton("Назад",null)
                    .setPositiveButton("Удалить",(dialog,which)->{
                        if(!ui.historyReady||!chat.equals(catalog.chatId())||card.getParent()!=ui.messages)return;
                        try{
                            if(!pendingDrafts.remove(chat,entry.turn))throw new IOException();
                            if(!entry.imageDigest.isEmpty())imageDrafts.removeTurn(chat,entry.turn);
                            removeRecoveredCard(entry,card);
                        }catch(Exception e){info.setText("Не удалось удалить сообщение. Повторите попытку.");}
                    }).show();
            });
            LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(8);ui.messages.addView(card,lp);ui.recoveredCards.put(entry,card);
        }
        syncRecoveredQueue();
    }
    private void removeRecoveredCard(ChatPendingDrafts.Entry entry,View card){
        ui.recoveredCards.remove(entry);ui.messages.removeView(card);syncRecoveredQueue();
    }
    private void syncRecoveredQueue(){
        int count=ui.recoveredCards.size();
        if(ui.recoveryResumeButton!=null)ui.recoveryResumeButton.setText(count>0?"Продолжить работу и очередь ("+count+")":"Продолжить работу");
        if(count==0){if(ui.recoveredQueueHeader!=null)ui.messages.removeView(ui.recoveredQueueHeader);ui.recoveredQueueHeader=null;ui.recoveredQueueAction=null;}
        else if(ui.recoveredQueueAction!=null)ui.recoveredQueueAction.setText("Восстановить очередь ("+count+")");
    }
    private boolean enqueueRecovered(String chat){
        if(catalog.scheduledChat(chat))return false;
        if(ui.recoveredCards.isEmpty())return true;
        if(!ui.historyReady||!tlsVerifierReady||ui.githubReview||githubAccountBusy||ui.resumeCard!=null||!chat.equals(catalog.chatId())){
            Toast.makeText(this,"Сначала завершите проверку или восстановление текущей задачи.",Toast.LENGTH_LONG).show();return false;
        }
        RouterProvider route=providerSelection.chat();String model=chatModel(route);
        if(model.trim().isEmpty()||!ProviderSecret.isSaved(this,route)){
            Toast.makeText(this,"Выберите модель и сохраните ключ.",Toast.LENGTH_LONG).show();return false;
        }
        ChatCatalog.Item project=catalog.activeChatProject();
        java.util.List<ChatSendQueue.Item> batch=new ArrayList<>();
        try{
            java.util.List<String> ids=pendingDrafts.ids(chat);
            for(ChatPendingDrafts.Entry entry:ui.recoveredCards.keySet()){
                if(!ids.contains(entry.turn))throw new IOException("Pending entry changed");
                if(!entry.imageDigest.isEmpty()){
                    if(!route.id.equals(entry.imageProvider)||!model.equals(entry.imageModel)||!imageRouteSupported(route,model)){
                        if(!catalogRequests.busy())loadModelCatalog();
                        Toast.makeText(this,companionText("Для восстановления фото выберите исходную модель с подтверждённой поддержкой изображений.","Select the original image-capable model to recover the photo."),Toast.LENGTH_LONG).show();return false;
                    }
                    if(imageDrafts.readTurn(chat,entry.turn,entry.imageDigest)==null){Toast.makeText(this,companionText("Фото потеряно. Удалите сообщение из сохранённой очереди.","Photo is missing. Remove the message from the recovered queue."),Toast.LENGTH_LONG).show();return false;}
                    batch.add(ChatSendQueue.Item.restoredImage(chat,entry.turn,route,model,entry.prompt,ui.effort,entry.imageDigest));
                }else batch.add(ChatSendQueue.Item.restoredPending(chat,entry.turn,route,model,entry.prompt,ui.effort,
                    automaticMemoryEnabled(),true,
                    true,chatGithubSession(catalog.chatId()),
                    project.repository,project.branch,project.githubAccountId));
            }
        }catch(Exception e){Toast.makeText(this,"Не удалось проверить сохранённые сообщения.",Toast.LENGTH_LONG).show();return false;}
        // The original durable pending entries stay in place until native acceptance.
        if(!ui.sendQueue.offerRecovered(batch)){Toast.makeText(this,"Не удалось восстановить очередь: проверьте её размер.",Toast.LENGTH_LONG).show();return false;}
        for(View card:ui.recoveredCards.values())ui.messages.removeView(card);
        ui.recoveredCards.clear();syncRecoveredQueue();
        for(ChatSendQueue.Item item:batch){
            nameChatFromPrompt(item.chatId,item.prompt);
            TextView bubble=addBubble(ui.messages,displayItemPrompt(item),true);ui.pendingBubbles.put(item,bubble);
            setPendingLabel(item,"Ожидает отправки");
            addPendingActions(item);
        }
        saveChatRoute();requestTaskNotices(false);updateQueueUi();scrollToLatest();return true;
    }
    private void clearInterruptedRecovery(){
        if(ui.interruptedRecovery!=null){ui.messages.removeView(ui.interruptedRecovery);ui.interruptedRecovery=null;}
        ui.recoveryResumeButton=null;
    }
    private void restoreActivity(JSONObject data,boolean hasSavedPlan,String turn){
        View last=ui.messages.getChildCount()==0?null:ui.messages.getChildAt(ui.messages.getChildCount()-1);
        ChatActivityPanel panel=new ChatActivityPanel(this,this::beginChatExport);panel.restore(data);
        rememberJournal(turn,panel);
        if(catalog.scheduledChat(ui.id))return;
        String recover=data.optString("recover_prompt","");
        if(data.optBoolean("recover_image_unavailable")){
            ui.messages.addView(label(companionText("Задача с фото прервана. Повторный платный запрос автоматически не выполняется. При необходимости отправьте фото заново.","Photo task interrupted. No paid request is automatically repeated. Send the photo again if needed."),13,MUTED));
            try{imageDrafts.removeTurn(ui.id,turn);}catch(IOException ignored){}
            return;
        }
        if(!recover.isEmpty()&&!hasSavedPlan&&!turn.isEmpty()&&last instanceof TextView&&!"/continue".equals(recover.trim())){
            LinearLayout recovery=vertical();ui.interruptedRecovery=recovery;
            recovery.setPadding(dp(12),dp(10),dp(12),dp(10));recovery.setBackground(glass());
            recovery.addView(heading("Задача прервана",16));
            recovery.addView(label(data.optBoolean("recover_has_plan")?
                "Подготовленные правки и расход сохранены. Ева продолжит план; публикация потребует подтверждения.":
                "История и расход сохранены. Ева использует доступные проверенные результаты; публикация потребует подтверждения.",13,MUTED));
            Button resume=action("Продолжить работу");ui.recoveryResumeButton=resume;stylePrimaryButton(resume);recovery.addView(resume);
            TextView inline=label("",12,MUTED);recovery.addView(inline);inline.setVisibility(View.GONE);
            resume.setOnClickListener(v->{
                if(ui.interruptedRecovery!=recovery||!ui.historyReady||ui.chatBusy||ui.githubReview||githubAccountBusy||!ui.sendQueue.isEmpty()||!tlsVerifierReady)return;
                RouterProvider route=providerSelection.chat();
                String model=chatModel(route);
                if(model.trim().isEmpty()||!ProviderSecret.isSaved(this,route)){
                    inline.setVisibility(View.VISIBLE);inline.setText("Выберите модель и сохраните ключ в настройках.");return;
                }
                ChatCatalog.Item project=catalog.activeChatProject();
                ChatSendQueue.Item item=ChatSendQueue.Item.retryAccepted(catalog.chatId(),turn,route,model,recover,ui.effort,
                    automaticMemoryEnabled(),true,
                    true,chatGithubSession(catalog.chatId()),
                    project.repository,project.branch,project.githubAccountId);
                if(!ui.sendQueue.offer(item))return;
                requestTaskNotices(false);ui.retryActivity.put(item,data);ui.pendingBubbles.put(item,(TextView)last);
                clearInterruptedRecovery();
                enqueueRecovered(item.chatId);setChatBusy(true);startNextMessage();scrollToLatest();
            });
            LinearLayout.LayoutParams recoveryLp=new LinearLayout.LayoutParams(-1,-2);recoveryLp.topMargin=dp(8);ui.messages.addView(recovery,recoveryLp);
        }
    }
    private void restoreGithubOutcome(JSONObject data,String turn){
        LinearLayout card=vertical();card.setPadding(dp(14),dp(12),dp(14),dp(12));card.setBackground(glass());
        card.addView(heading("Изменения GitHub",18));
        card.addView(label(data.optString("repository")+" / "+data.optString("branch"),14,0xffd5e0f5));
        String state=data.optString("state"),notice;
        switch(state){
            case "published":notice="GitHub: commit и push выполнены";break;
            case "cancelled":notice="Публикация отменена";break;
            case "pending":notice="Предложение не опубликовано.";break;
            case "publishing":case "uncertain":notice="Результат не подтверждён. Проверьте ветку перед повтором.";break;
            default:notice="Публикация заблокирована или не выполнена";
        }
        String error=data.optString("error","");
        if(!error.isEmpty()&&!error.equals("null"))notice+="\n"+GithubPicker.error("ERR\n"+error,error)+"\n"+error;
        TextView status=label(notice,14,state.equals("published")?0xff80dfb4:TEXT);card.addView(status);
        if(!catalog.scheduledChat(ui.id)&&data.optBoolean("recoverable")&&!state.equals("published")&&!state.equals("cancelled")){
            addGithubRetry(card,catalog.chatId(),turn);
        }
        String url=data.optString("url");if(state.equals("published")&&!url.isEmpty()){TextView link=label(url,13,0xff80dfb4);link.setTextIsSelectable(true);card.addView(link);}
        if(state.equals("published")&&!catalog.scheduledChat(ui.id))addGithubCi(card,catalog.chatId(),data.optString("repository"),data.optString("branch"),data.optString("sha"),turn,true);
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(8);ui.messages.addView(card,lp);
    }
    private void addGithubCi(LinearLayout card,String chat,String repository,String branch,String sha,String turn,boolean initial){
        if(!sha.matches("[0-9a-fA-F]{40}")||repository.isEmpty()||branch.isEmpty())return;
        TextView status=label("CI: результат ещё не проверен",13,MUTED);card.addView(status);
        Button check=action("Проверить CI");card.addView(check);
        Button diagnose=action("Разобрать ошибки CI");card.addView(diagnose);diagnose.setVisibility(View.GONE);
        final ChatRuntime owner=runtimeIfPresent(chat);
        if(owner==null)return;
        final String actionKey=GithubCiActions.key(chat,repository,branch,sha,turn);
        android.content.SharedPreferences receipts=getSharedPreferences("github_ci_action_receipts",MODE_PRIVATE);
        GithubCiActions actions=new GithubCiActions(actionKey,key->receipts.getBoolean(key,false),key->receipts.edit().putBoolean(key,true).apply());
        check.setVisibility(actions.canCheck()?View.VISIBLE:View.GONE);
        int[] retries={initial?40:0};
        class CiController {
        final Runnable retry=()->{
            if(runtimeIfPresent(chat)==owner&&card.getParent()!=null&&!isDestroyed())inspect(false);
        };
        void inspect(boolean manual){
            if((manual&&!actions.canCheck())||ciChecksInFlight.contains(actionKey))return;
            coreHandler.removeCallbacks(retry);
            if(isDestroyed()||runtimeIfPresent(chat)!=owner||githubSession.isEmpty()||!getPreferences(0).getBoolean("use_github_account",false)){
                status.setText("CI: подключите GitHub и включите доступ.");return;
            }
            ChatCatalog.Item project=catalog.project(catalog.projectForChat(chat));
            if(project==null||!repository.equalsIgnoreCase(project.repository)||!branch.equals(project.branch)){
                status.setText("CI: привязка проекта изменилась.");return;
            }
            final String session=githubSession;final long accountId=project.githubAccountId;
            if(manual){actions.consumeCheck();retries[0]=40;}
            ciChecksInFlight.add(actionKey);
            check.setEnabled(false);check.setVisibility(View.GONE);diagnose.setVisibility(View.GONE);status.setText("CI: проверяем опубликованный коммит…");
            new Thread(()->{
                String response;
                try{
                    GithubAccount account=GithubAccount.require(MainActivity.this,session);
                    if(new JSONObject(account.scope).getLong("id")!=accountId)throw new IllegalStateException();
                    response=NativeBridge.githubAccountRequestWithTurn(getFilesDir().getAbsolutePath(),"ci_status",account.token,
                        account.scopeFor(repository,branch),new JSONObject().put("sha",sha).toString(),chat,turn);
                }catch(GithubDeviceLogin.ReauthRequired e){response="ERR\ngithub_auth_failed";}
                catch(Exception|LinkageError e){response=null;}
                final String result=response;
                runOnUiThread(()->{
                    ciChecksInFlight.remove(actionKey);
                    if(isDestroyed()||runtimeIfPresent(chat)!=owner)return;
                    check.setEnabled(true);check.setVisibility(actions.canCheck()?View.VISIBLE:View.GONE);
                    if(!session.equals(githubSession)){status.setText("CI: подключение GitHub изменилось.");return;}
                    try{
                        if(result==null||!result.startsWith("OK\n"))throw new IllegalStateException();
                        JSONObject value=new JSONObject(result.substring(3));
                        if(!sha.equals(value.getString("sha")))throw new IllegalStateException();
                        JSONArray rows=value.getJSONArray("items");int total=value.getInt("total_count");
                        if(total==0){if(GithubPicker.pollCi(total,0,retries[0],true)){retries[0]--;coreHandler.postDelayed(retry,30000);}status.setText("CI: запуски для этого коммита ещё не найдены.");return;}
                        int passed=0,failed=0,active=0,other=0;
                        StringBuilder detail=new StringBuilder();
                        for(int i=0;i<rows.length();i++){
                            JSONObject run=rows.getJSONObject(i);
                            String state=run.optString("status"),conclusion=run.optString("conclusion");
                            if(!state.equals("completed"))active++;
                            else if(conclusion.equals("success"))passed++;
                            else if(conclusion.equals("failure")||conclusion.equals("startup_failure")||conclusion.equals("timed_out")||conclusion.equals("action_required"))failed++;
                            else other++;
                            if(i<10)detail.append("\n").append(visibleReviewText(run.optString("name"))).append(": ").append(visibleReviewText(state.equals("completed")?conclusion:state));
                        }
                        boolean truncated=value.optBoolean("truncated")||total!=rows.length();
                        String ciState=value.optString("ci_state","pending");
                        boolean verificationPending=!"unavailable".equals(ciState)&&(!value.optBoolean("readback_verified")||(!"success".equals(ciState)&&!"failed".equals(ciState)));
                        String settling="success".equals(ciState)?"\nНаблюдаемые проверки устойчиво успешны; возможны более поздние запуски.":
                            value.optBoolean("ci_settling")?"\nВсе наблюдаемые проверки успешны; ожидается повторное подтверждение.":
                            "failed".equals(ciState)?"":"unavailable".equals(ciState)?"\nДолговечная квитанция проверки недоступна.":"\nИтог CI ещё не подтверждён.";
                        status.setText("CI · "+sha.substring(0,7)+" · "+total+" запуск(ов)\nУспех: "+passed+" · Ошибки: "+failed+" · Активные: "+active+" · Другие: "+other
                            +(truncated?"\nСписок запусков неполный или нестабильный; общий успех не подтверждён.":"")
                            +(rows.length()>10?"\nПоказаны первые 10 названий.":"")+detail+settling+
                            (value.has("readback_verified")?(value.optBoolean("readback_verified")?"\nСостав и содержимое изменений подтверждены.":"\nПроверка содержимого не подтверждена."):""));
                        if(GithubPicker.pollCi(total,active,retries[0],verificationPending||truncated||other>0)){retries[0]--;coreHandler.postDelayed(retry,30000);}
                        diagnose.setVisibility(failed>0&&actions.canDiagnose()?View.VISIBLE:View.GONE);
                    }catch(Exception e){
                        status.setText("CI: "+GithubPicker.error(result,"результат не удалось проверить."));
                        if(retries[0]>0){retries[0]--;coreHandler.postDelayed(retry,30000);}
                    }
                });
            }).start();
        }
        }
        CiController controller=new CiController();
        check.setOnClickListener(v->controller.inspect(true));
        diagnose.setOnClickListener(v->{
            if(!actions.canDiagnose())return;
            if(!ui.historyReady||ui.chatBusy||ui.githubReview||githubAccountBusy||!ui.sendQueue.isEmpty()||!chat.equals(catalog.chatId()))return;
            ChatCatalog.Item project=catalog.activeChatProject();
            if(!repository.equalsIgnoreCase(project.repository)||!branch.equals(project.branch)||githubSession.isEmpty()
                ||!getPreferences(0).getBoolean("use_github_account",false))return;
            if(composer.getText().length()!=0||hasAttachmentDraft()||replyDrafts.hasDraft(chat)){Toast.makeText(this,"Сначала сохраните или очистите черновик.",Toast.LENGTH_SHORT).show();return;}
            String repairPrompt="Проверь GitHub Actions для опубликованного коммита "+sha+" в "+repository+
                ". Изучи упавшие задания, логи и аннотации, исправь причины без отключения проверок. Проверь текущий HEAD, подготовь полный исправляющий коммит.";
            if(submitChat(repairPrompt,false,repairPrompt)){
                actions.consumeDiagnosis();check.setVisibility(View.GONE);diagnose.setVisibility(View.GONE);
            }
        });
        if(initial)controller.inspect(false);
        else if(!actions.canCheck())status.setText("CI: действие уже отправлено. Следующие действия появятся в новом ответе.");
    }
    private String displayItemPrompt(ChatSendQueue.Item item){return (item.imageDigest.isEmpty()?"":companionText("Фото","Photo")+" · ")+displayPrompt(item.prompt);}
    private String displayPrompt(String prompt){return "/continue".equals(prompt)?companionText("Продолжить сохранённую задачу","Continue saved task"):ChatMessageReply.display(prompt,"en".equals(java.util.Locale.getDefault().getLanguage()));}
    private void clearResumeCard(){clearResumeCard(ui);}
    private void clearResumeCard(ChatRuntime run){
        if(run.resumeCard!=null){run.messages.removeView(run.resumeCard);run.resumeCard=null;}
    }
    private void showResumeCard(String chat,String repository,String branch){showResumeCard(ui,chat,repository,branch);}
    private void showResumeCard(ChatRuntime run,String chat,String repository,String branch){
        if(!chat.equals(run.id)||repository.isEmpty()||branch.isEmpty())return;
        clearResumeCard(run);
        LinearLayout card=vertical();run.resumeCard=card;
        card.setPadding(dp(14),dp(12),dp(14),dp(12));card.setBackground(glass());
        card.addView(heading("Работа приостановлена",18));
        card.addView(label("Ева сохранила подготовленные изменения. Можно продолжить задачу без повторной подготовки всего плана.",14,0xffd5e0f5));
        card.addView(label(repository+" / "+branch,13,MUTED));
        card.addView(label("Продолжение использует выбранную модель, её токены и текущие разрешения GitHub.",12,MUTED));
        Button resume=action("Продолжить работу");card.addView(resume);
        Button later=action("Не сейчас");card.addView(later);
        later.setOnClickListener(v->{
            if(ui!=run||run.resumeCard!=card)return;
            clearResumeCard(run);
            chatStatus.setText("План сохранён. Откройте чат, чтобы продолжить.");chatStatus.setVisibility(View.VISIBLE);
        });
        resume.setOnClickListener(v->{
            if(ui!=run||run.resumeCard!=card||!run.historyReady||run.chatBusy||run.githubReview||githubAccountBusy||!run.sendQueue.isEmpty()||!chat.equals(catalog.chatId())){
                Toast.makeText(this,"Завершите текущую операцию перед продолжением.",Toast.LENGTH_SHORT).show();return;
            }
            ChatCatalog.Item project=catalog.activeChatProject();
            if(!repository.equalsIgnoreCase(project.repository)||!branch.equals(project.branch)||githubSession.isEmpty()
                ||!getPreferences(0).getBoolean("use_github_account",false)){
                Toast.makeText(this,"Подключите прежний аккаунт и репозиторий GitHub.",Toast.LENGTH_LONG).show();return;
            }
            if(composer.getText().length()!=0||hasAttachmentDraft()){Toast.makeText(this,"Сначала сохраните или очистите черновик.",Toast.LENGTH_SHORT).show();return;}
            RouterProvider route=providerSelection.chat();
            if(!ProviderSecret.isSaved(this,route)||chatModel(route).trim().isEmpty()){
                Toast.makeText(this,"Выберите модель и сохраните ключ.",Toast.LENGTH_LONG).show();return;
            }
            // Internal compatibility command; no command is exposed in the composer.
            submitChat("/continue");
        });
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(8);run.messages.addView(card,lp);
    }
    private void addGithubRetry(LinearLayout card,String chat,String turn){
        if(turn.isEmpty())return;
        Button retry=action("Проверить и повторить публикацию");card.addView(retry);
        retry.setOnClickListener(v->retryGithub(chat,turn,card));
    }
    private void retryGithub(String chat,String turn,View anchor){
        if(ChatCatalog.isPersonalChat(chat)||!ui.historyReady||ui.githubReview||githubAccountBusy||!ui.sendQueue.isEmpty()||!chat.equals(catalog.chatId()))return;
        if(githubSession.isEmpty()||!getPreferences(0).getBoolean("use_github_account",false)){
            Toast.makeText(this,"Подключите прежний аккаунт GitHub и включите доступ в настройках.",Toast.LENGTH_LONG).show();return;
        }
        ChatCatalog.Item project=catalog.activeChatProject();
        // Reopening never carries an automatic publication grant, even in Full mode.
        ChatSendQueue.Item item=ChatSendQueue.Item.recovery(chat,turn,githubSession,project.repository,project.branch,project.githubAccountId);
        setGithubBusy(true);setChatBusy(true);
        EvaBackgroundService.execute(getApplicationContext(),()->{
            String result;
            try{
                GithubAccount account=GithubAccount.require(this,item.githubSession);
                result=NativeBridge.githubAccountRequestWithTurn(getFilesDir().getAbsolutePath(),"recover_plan",account.token,scopeForTurn(account,item),"",chat,turn);
            }catch(GithubDeviceLogin.ReauthRequired e){result="ERR\ngithub_auth_failed";}
            catch(Exception|LinkageError e){result=null;}
            final String response=result;
            runOnUiThread(()->{
                setGithubBusy(false);if(isDestroyed())return;setChatBusy(false);
                if(!chat.equals(catalog.chatId())||!item.githubSession.equals(githubSession))return;
                try{
                    if(response==null||!response.startsWith("OK\n"))throw new IllegalStateException();
                    JSONObject restored=new JSONObject(response.substring(3));
                    View oldCard=anchor;
                    while(oldCard.getParent() instanceof View&&oldCard.getParent()!=ui.messages)oldCard=(View)oldCard.getParent();
                    if(oldCard.getParent()==ui.messages)ui.messages.removeView(oldCard);
                    reviewGithub(item,restored,null);
                }catch(Exception e){Toast.makeText(this,GithubPicker.error(response,"Не удалось восстановить сохранённый план."),Toast.LENGTH_LONG).show();}
            });
        });
    }
    private boolean saveChatOutcome(ChatSendQueue.Item item,String state){
        try{return "OK".equals(NativeBridge.recordChatOutcome(getFilesDir().getAbsolutePath(),item.chatId,item.turnId,state));}
        catch(Exception|LinkageError e){return false;}
    }
    private String chatGithubSession(String chat){
        return !ChatCatalog.isPersonalChat(chat)&&!AssistantPrompt.CHAT_ID.equals(chat)&&getPreferences(0).getBoolean("use_github_account",false)?githubSession:"";
    }
    private void submitChat(){
        if(catalog.scheduledChat(catalog.chatId()))return;
        String userPrompt=composer.getText().toString().trim();
        if(attachmentReadingChat.equals(catalog.chatId())||imageDrafts.isImporting(catalog.chatId()))return;
        List<ChatAttachmentDrafts.FileData> files=attachmentDrafts.get(catalog.chatId());
        if(userPrompt.isEmpty()&&files.isEmpty()&&!hasImageDraft(catalog.chatId()))return;
        String title=userPrompt.isEmpty()?companionText("Вложения","Attachments"):userPrompt;
        String textualRequest=userPrompt.isEmpty()?(hasImageDraft(catalog.chatId())?companionText("Опиши это фото.","Describe this image."):companionText("Файлы приложены для контекста. Уточни, что с ними нужно сделать.","Files are attached for context. Ask what I want to do with them.")):userPrompt;
        String withReply=ChatMessageReply.compose(textualRequest,replyDrafts.get(catalog.chatId()));
        try{submitChat(ChatAttachmentDrafts.compose(withReply,files),true,title);}
        catch(ChatAttachmentDrafts.AttachmentException error){composer.setError(attachmentError(error.reason));}
    }
    private void submitChat(String prompt){submitChat(prompt,false,prompt);}
    private boolean submitChat(String prompt,boolean consumeAttachments,String titlePrompt){
        if(catalog.scheduledChat(ui.id)||prompt.isEmpty()||ui.id.isEmpty()||!ui.id.equals(catalog.chatId())||!ui.historyReady||!tlsVerifierReady||ui.githubReview||ui.sendQueue.isFull()||deletingChats.contains(ui.id))return false;
        if(AssistantPrompt.CHAT_ID.equals(catalog.chatId())&&AssistantConversation.state().busy()){
            composer.setError("Дождитесь ответа голосового помощника");return false;
        }
        if(prompt.getBytes(StandardCharsets.UTF_8).length>16000){composer.setError("Сообщение слишком длинное");return false;}
        RouterProvider route=providerSelection.chat();
        String model=chatModel(route);
        if(model.trim().isEmpty()||!ProviderSecret.isSaved(this,route)){
            composer.setError("Выберите модель и сохраните ключ в настройках");return false;
        }
        if(githubAccountBusy){composer.setError("Дождитесь завершения операции GitHub");return false;}
        restoreChatAccess();
        ChatCatalog.Item project=catalog.activeChatProject();
        ChatImageDrafts.Image image=consumeAttachments?imageDraft(catalog.chatId()):null;
        if(consumeAttachments&&brokenImageDrafts.contains(catalog.chatId())){composer.setError(companionText("Фото недоступно. Удалите или выберите его заново.","Photo unavailable. Remove or select it again."));return false;}
        if(image!=null&&prompt.trim().startsWith("/")){composer.setError(companionText("Команды с фото не поддерживаются.","Commands with photos are not supported."));return false;}
        if(image!=null&&!imageRouteSupported(route,model)){
            if(!catalogRequests.busy())loadModelCatalog();
            composer.setError(companionText("Поддержка фото не подтверждена. Выберите модель с поддержкой изображений.","Photo support unconfirmed. Select an image-capable model."));return false;
        }
        ChatSendQueue.Item item=image!=null?ChatSendQueue.Item.image(catalog.chatId(),route,model,prompt,ui.effort,image.digest):
            new ChatSendQueue.Item(catalog.chatId(),route,model,prompt,ui.effort,automaticMemoryEnabled(),true,true,chatGithubSession(catalog.chatId()),project.repository,project.branch,project.githubAccountId,(ChatCatalog.isPersonalChat(catalog.chatId())||AssistantPrompt.CHAT_ID.equals(catalog.chatId()))?0:ui.accessMode.grant());
        if(!ui.sendQueue.canOffer(item))return false;
        if(!"/continue".equals(prompt)){
            try{
                if(image!=null)imageDrafts.stageTurn(item.chatId,item.turnId,image.digest);
                if(!pendingDrafts.enqueue(item.chatId,item.turnId,item.prompt,item.imageDigest,image==null?"":item.provider.id,image==null?"":item.model))throw new IOException();
            }catch(Exception e){
                if(image!=null)try{imageDrafts.removeTurn(item.chatId,item.turnId);}catch(IOException ignored){}
                composer.setError("Не удалось сохранить очередь. Восстановите черновики или повторите попытку.");return false;
            }
        }
        if(!ui.sendQueue.offer(item))return false;
        if(image!=null){try{imageDrafts.clearDraft(item.chatId);}catch(IOException ignored){}imageDraftCache.remove(item.chatId);brokenImageDrafts.remove(item.chatId);}
        saveChatRoute();nameChatFromPrompt(item.chatId,titlePrompt);
        if(consumeAttachments&&ChatMessageReply.hasReply(prompt)){replyDrafts.put(item.chatId,"");refreshReplyBanner();}
        clearInterruptedRecovery();
        requestTaskNotices(false);
        closeComposerMenu();
        if(ui.emptyChat!=null){ui.messages.removeView(ui.emptyChat);ui.emptyChat=null;applyCompanionSettings();}
        TextView bubble=addBubble(ui.messages,displayItemPrompt(item),true);ui.pendingBubbles.put(item,bubble);
        setPendingLabel(item,"Ожидает отправки");
        addPendingActions(item);
        if(consumeAttachments&&!attachmentDrafts.clear(item.chatId))Toast.makeText(this,companionText("Не удалось очистить вложения черновика","Could not clear draft attachments"),Toast.LENGTH_LONG).show();
        chatDrafts.put(item.chatId,"");composer.setText("");composer.setError(null);refreshAttachmentDraft();
        setChatBusy(true);scrollToLatest();startNextMessage();return true;
    }
    private String scopeForTurn(GithubAccount account,ChatSendQueue.Item item)throws Exception{
        if(!item.githubRepository.isEmpty()&&new JSONObject(account.scope).getLong("id")!=item.githubAccountId)
            throw new IllegalStateException("Project GitHub account changed");
        return account.scopeFor(item.githubRepository,item.githubBranch);
    }
    private void startNextMessage(){
        if(isDestroyed()||isFinishing()||githubAccountBusy)return;
        for(ChatRuntime run:chats.values()){
            if(!run.githubReview&&run.sendQueue.canBegin())dispatchSlots.request(run.id);
            else dispatchSlots.cancelWaiting(run.id);
        }
        String id;
        while((id=dispatchSlots.beginNext())!=null){
            ChatRuntime run=runtimeIfPresent(id);
            if(run==null||run.githubReview||!run.sendQueue.canBegin()){dispatchSlots.complete(id);continue;}
            startChatTurn(run);
        }
        updateQueueUi(ui);pruneIdleChatViews();
    }
    private void startChatTurn(ChatRuntime run){
        ChatSendQueue.Item item=run.sendQueue.begin();
        if(item==null){dispatchSlots.complete(run.id);return;}
        if(ui==run)closeActivityJournal();
        run.companionPartial=false;setCompanionMood(item.chatId,EvaCompanionState.THINKING);
        if("/continue".equals(item.prompt)||item.persisted)EvaTaskNotice.clearChat(getApplicationContext(),item.chatId);
        run.failedActivity.remove(item);
        removePendingActions(run,item);
        TextView outgoing=run.pendingBubbles.get(item);
        ChatActivityPanel activity=new ChatActivityPanel(this,this::beginChatExport);
        JSONObject previousData=run.retryActivity.remove(item);
        if(previousData!=null)activity.resume(previousData);
        rememberJournal(run,item.turnId,activity);run.activeJournal=activity;
        if(outgoing!=null)outgoing.setText(displayItemPrompt(item));
        if(ui==run)refreshJournalBubble();
        updateQueueUi(run);
        restoreChatAccess(run);
        final boolean automatic=item.imageDigest.isEmpty()&&run.accessMode.allowsAutomaticPublish(item.accessGrant,item.githubRepository,item.githubBranch,item.githubRepository,item.githubBranch);
        final boolean[] resumeSaved={false};
        final java.util.concurrent.atomic.AtomicBoolean projectDraftReady=new java.util.concurrent.atomic.AtomicBoolean();
        final String projectId=catalog.projectForChat(item.chatId);
        try{EvaBackgroundService.execute(getApplicationContext(),()->{
            DiagnosticLog.record(DiagnosticLog.Event.CHAT_START,(item.useTools?1:0)|(item.useNetwork?2:0));
            String reply;
            try{
                if(isDestroyed())throw new IllegalStateException("Activity destroyed before dispatch");
                if(!item.githubSession.isEmpty()&&!getPreferences(0).getBoolean("use_github_account",false))throw new IllegalStateException("GitHub disabled");
                GithubAccount account=item.githubSession.isEmpty()?null:GithubAccount.require(this,item.githubSession);
                if(isDestroyed()||isFinishing())throw new IllegalStateException("Activity unavailable before dispatch");
                NativeBridge.ChatProgress progress=(kind,detail)->{
                    if("personal_project_draft_ready".equals(kind)){projectDraftReady.set(true);return;}
                    if("accepted".equals(kind)){
                        // Native has durably accepted the turn; remove the UI-only draft even if the screen is gone.
                        try{pendingDrafts.remove(item.chatId,item.turnId);}catch(Exception ignored){}
                    }
                    runOnUiThread(()->{
                        if(isDestroyed())return;
                        if("accepted".equals(kind)){
                            item.persisted=true;
                            run.activeTurn=item;
                            run.stopRequested=false;
                            if(ui==run)updateSendAvailability();
                        }
                        if("resume_available".equals(kind))resumeSaved[0]=true;
                        if("resume_cleared".equals(kind)){resumeSaved[0]=false;clearResumeCard(run);}
                        boolean follow=ui==run&&!messageScroll.canScrollVertically(1);
                        activity.accept(kind,detail);
                        if(ui==run&&run.activeJournal==activity)refreshJournalBubble();
                        if(run.activeTurn==item){
                            if("partial".equals(kind)||"budget".equals(kind))run.companionPartial=true;
                            setCompanionMood(item.chatId,EvaCompanionState.progress(run.companionMood,kind,detail));
                        }
                        if(follow)scrollToLatest();
                    });
                };
                if(item.imageDigest.isEmpty()){
                    reply=NativeBridge.chat(ProviderSecret.load(this,item.provider),item.model,item.prompt,getFilesDir().getAbsolutePath(),item.turnId,item.chatId,projectId,item.provider.id,item.effort.id,item.useMemory&&automaticMemoryEnabled(),item.useTools,item.useNetwork,account==null?"":account.token,account==null?"":scopeForTurn(account,item),automatic,getPreferences(0).getBoolean("trace_metrics",true),progress);
                }else{
                    ChatImageDrafts.Image staged=imageDrafts.readTurn(item.chatId,item.turnId,item.imageDigest);
                    if(staged==null)reply="ERR\n"+companionText("Фото недоступно. Отправка без него запрещена.","Photo unavailable. Sending without it is blocked.");
                    else reply=NativeBridge.chatWithImage(ProviderSecret.load(this,item.provider),item.model,item.prompt,getFilesDir().getAbsolutePath(),item.turnId,item.chatId,projectId,item.provider.id,item.effort.id,false,false,false,"","",false,getPreferences(0).getBoolean("trace_metrics",true),progress,"image/jpeg",staged.jpeg,staged.digest);
                }
            }catch(GithubDeviceLogin.ReauthRequired e){reply="ERR\nСессия GitHub истекла. Отмените очередь, отключите аккаунт и войдите снова в настройках.";}
            catch(Exception|LinkageError e){reply=null;}
            JSONObject proposal=null;
            if(reply!=null&&reply.startsWith("OK_PLAN\n")){
                try{JSONObject envelope=new JSONObject(reply.substring(8));proposal=envelope.getJSONObject("plan");reply="OK\n"+envelope.getString("text");}
                catch(JSONException e){reply="ERR\nНе удалось прочитать предложение GitHub";proposal=null;}
            }
            DiagnosticLog.record(reply!=null&&reply.startsWith("OK\n")?DiagnosticLog.Event.CHAT_OK:DiagnosticLog.Event.CHAT_ERROR,0);
            final String result=reply;final JSONObject review=proposal;
            if(result!=null&&result.startsWith("OK\n")){
                try{pendingDrafts.remove(item.chatId,item.turnId);}catch(Exception ignored){}
            }
            if(!item.imageDigest.isEmpty()&&result!=null&&(result.startsWith("OK\n")||result.startsWith("CANCELLED")))try{imageDrafts.removeTurn(item.chatId,item.turnId);}catch(IOException ignored){}
            runOnUiThread(()->{
                if(isDestroyed()){
                    EvaTaskNotice.post(getApplicationContext(),item.chatId,item.turnId,
                        result==null||!result.startsWith("OK\n")?EvaTaskNotice.Kind.ATTENTION:review!=null?EvaTaskNotice.Kind.REVIEW:EvaTaskNotice.Kind.REPLY);
                    return;
                }
                dispatchSlots.complete(run.id);
                run.activeTurn=null;
                if(run.activeJournal==activity)run.activeJournal=null;
                if(ui==run)refreshJournalBubble();
                run.stopRequested=false;
                if(ui==run)updateSendAvailability();
                if("CANCELLED".equals(result)||"CANCELLED_PARTIAL".equals(result)){
                    activity.cancelled();setCompanionMood(item.chatId,EvaCompanionState.IDLE);
                    run.sendQueue.complete(item);
                    run.pendingBubbles.remove(item);
                    if("CANCELLED_PARTIAL".equals(result))Toast.makeText(this,"Часть журнала не сохранена",Toast.LENGTH_LONG).show();
                    updateQueueUi(run);
                    startNextMessage();
                    return;
                }
                if(result!=null&&result.startsWith("OK\n")){
                    boolean follow=ui==run&&!messageScroll.canScrollVertically(1);
                    activity.finish(true);
                    setCompanionMood(item.chatId,review!=null||run.companionPartial||resumeSaved[0]?EvaCompanionState.WAITING:EvaCompanionState.SUCCESS);
                    memoryLoaded=false;
                    if(currentPage==4)refreshMemory();
                    run.sendQueue.complete(item);
                    TextView bubble=run.pendingBubbles.remove(item);
                    TextView answerBubble=null;
                    if(bubble!=null){
                        bubble.setText(displayPrompt(item.prompt));
                        int index=run.messages.indexOfChild(bubble);
                        if(index>=0){
                            answerBubble=addBubbleAt(run.messages,result.substring(3),false,index+1);run.messageJournals.put(answerBubble,activity);
                            if(projectDraftReady.get()&&review==null)addPersonalProjectDraftAction(run,answerBubble,result.substring(3));
                        }
                    }
                    if(resumeSaved[0])showResumeCard(run,item.chatId,item.githubRepository,item.githubBranch);
                    if(review!=null)reviewGithub(run,item,review,answerBubble);
                    else{
                        EvaTaskNotice.post(getApplicationContext(),item.chatId,item.turnId,
                            resumeSaved[0]?EvaTaskNotice.Kind.ATTENTION:EvaTaskNotice.Kind.REPLY);
                    }
                    updateQueueUi(run);startNextMessage();
                    // Never clear a newer draft or steal focus when a reply arrives.
                    if(follow)scrollToLatest();
                }else{
                    activity.finish(false);setCompanionMood(item.chatId,EvaCompanionState.ERROR);run.failedActivity.put(item,activity);
                    run.sendQueue.fail(item);
                    setPendingLabel(run,item,"Ошибка · ожидает повтора");
                    String error=result==null?"":result.replaceFirst("^ERR\\n","");
                    run.pausedQueueError=ChatFailureText.describe(error);
                    updateQueueUi(run);startNextMessage();
                    EvaTaskNotice.post(getApplicationContext(),item.chatId,item.turnId,EvaTaskNotice.Kind.ATTENTION);
                }
            });
        });}catch(RuntimeException failure){
            dispatchSlots.complete(run.id);run.activeTurn=null;run.activeJournal=null;
            activity.finish(false);run.failedActivity.put(item,activity);run.sendQueue.fail(item);
            run.pausedQueueError=companionText("Не удалось запустить запрос","Could not start request");
            setPendingLabel(run,item,run.pausedQueueError);updateQueueUi(run);
        }
    }
    private void setPendingLabel(ChatSendQueue.Item item,String state){setPendingLabel(ui,item,state);}
    private void setPendingLabel(ChatRuntime run,ChatSendQueue.Item item,String state){
        TextView bubble=run.pendingBubbles.get(item);if(bubble==null)return;
        String prompt=displayItemPrompt(item);
        android.text.SpannableString text=new android.text.SpannableString(prompt+"\n"+state);
        int start=prompt.length()+1;
        text.setSpan(new android.text.style.RelativeSizeSpan(.72f),start,text.length(),android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        text.setSpan(new android.text.style.ForegroundColorSpan(0xffc4cce5),start,text.length(),android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        bubble.setText(text);
    }
    private void updateQueueUi(){updateQueueUi(ui);}
    private void updateQueueUi(ChatRuntime run){
        int size=run.sendQueue.size();
        run.chatBusy=run.historyLoading||size>0||run.githubReview;
        if(!run.sendQueue.isPaused())run.pausedQueueError="";
        if(ui!=run){updateHomeAvailability();renderUpdate();refreshEvaNavigation();return;}
        setChatBusy(run.chatBusy);
        cancelQueue.setVisibility(run.sendQueue.isPaused()?View.VISIBLE:View.GONE);
        retryQueue.setVisibility(run.sendQueue.isPaused()?View.VISIBLE:View.GONE);
        if(run.sendQueue.isPaused())chatStatus.setText((run.pausedQueueError.isEmpty()?"":run.pausedQueueError+"\n")+"Очередь на паузе ("+size+")");
        else if(run.githubReview)chatStatus.setText(run.sendQueue.waitingCount()>0?"После подтверждения: "+run.sendQueue.waitingCount():"");
        else if(size>0&&!dispatchSlots.running(run.id))chatStatus.setText(companionText("Ожидает свободного слота","Waiting for a free chat slot"));
        else if(size>0)chatStatus.setText(run.sendQueue.waitingCount()>0?"Следом: "+run.sendQueue.waitingCount()+(run.sendQueue.isFull()?" · Лимит очереди":""):"");
        else if(run.historyLoading)chatStatus.setText("Загрузка истории…");
        else if(run.historyReady)chatStatus.setText(tlsVerifierReady?"":tlsVerifierError);
        else chatStatus.setText("");
        chatStatus.setVisibility(chatStatus.length()==0?View.GONE:View.VISIBLE);
    }
    private ImageButton queueIcon(int resource,String description,boolean destructive){
        ImageButton button=new ImageButton(this);
        button.setImageResource(resource);button.setScaleType(ImageView.ScaleType.CENTER_INSIDE);
        button.setImageTintList(android.content.res.ColorStateList.valueOf(destructive?0xffffa9b5:0xffbfd8f5));
        button.setContentDescription(description);button.setTooltipText(description);
        button.setPadding(dp(12),dp(12),dp(12),dp(12));
        button.setBackgroundTintList(null);
        button.setBackground(new android.graphics.drawable.RippleDrawable(
            android.content.res.ColorStateList.valueOf(0x33ffffff),
            rounded(destructive?0x402b1828:0x50223047,destructive?0x60ce7788:0x604b5c7d,12),null));
        return button;
    }
    private void addPendingActions(ChatSendQueue.Item item){
        TextView bubble=ui.pendingBubbles.get(item);
        if(bubble==null||!ui.sendQueue.canCancelWaiting(item)||ui.pendingActions.containsKey(item))return;
        int index=ui.messages.indexOfChild(bubble);if(index<0)return;
        LinearLayout row=new LinearLayout(this);row.setGravity(android.view.Gravity.END|android.view.Gravity.CENTER_VERTICAL);
        ImageButton edit=queueIcon(R.drawable.ic_queue_edit,"Редактировать сообщение",false);
        ImageButton cancel=queueIcon(R.drawable.ic_queue_cancel,"Отменить отправку",true);
        row.addView(edit,new LinearLayout.LayoutParams(dp(48),dp(48)));
        LinearLayout.LayoutParams cancelLp=new LinearLayout.LayoutParams(dp(48),dp(48));cancelLp.leftMargin=dp(6);row.addView(cancel,cancelLp);
        LinearLayout.LayoutParams rowLp=new LinearLayout.LayoutParams(-2,-2);
        rowLp.gravity=android.view.Gravity.END;rowLp.topMargin=dp(4);
        ui.messages.addView(row,index+1,rowLp);ui.pendingActions.put(item,row);
        edit.setEnabled(item.imageDigest.isEmpty());
        edit.setOnClickListener(v->editWaitingMessage(item));
        cancel.setOnClickListener(v->confirmCancelWaiting(item));
    }
    private void removePendingActions(ChatSendQueue.Item item){removePendingActions(ui,item);}
    private void removePendingActions(ChatRuntime run,ChatSendQueue.Item item){
        View row=run.pendingActions.remove(item);if(row!=null)run.messages.removeView(row);
    }
    private void removeWaitingBubble(ChatSendQueue.Item item){
        removePendingActions(item);
        TextView bubble=ui.pendingBubbles.remove(item);if(bubble!=null)ui.messages.removeView(bubble);
    }
    private void focusQueueDraft(){
        composer.setError(null);composer.requestFocus();
        android.view.inputmethod.InputMethodManager ime=getSystemService(android.view.inputmethod.InputMethodManager.class);
        if(ime!=null)ime.showSoftInput(composer,android.view.inputmethod.InputMethodManager.SHOW_IMPLICIT);
    }
    private void editWaitingMessage(ChatSendQueue.Item item){
        if(!item.imageDigest.isEmpty())return;
        if(!ui.sendQueue.canCancelWaiting(item)||!item.chatId.equals(catalog.chatId())){
            Toast.makeText(this,"Сообщение уже выполняется или недоступно.",Toast.LENGTH_SHORT).show();return;
        }
        if(composer.length()!=0||replyDrafts.hasDraft(ui.id)||hasAttachmentDraft()){
            focusQueueDraft();composer.setError("Сначала отправьте или очистите текущий черновик.");return;
        }
        try{if(!ui.sendQueue.editWaiting(item,pendingDrafts))throw new IOException();}
        catch(Exception e){Toast.makeText(this,"Не удалось перенести сообщение в черновик.",Toast.LENGTH_LONG).show();return;}
        removeWaitingBubble(item);
        replyDrafts.put(ui.id,ChatMessageReply.draftFromPrompt(item.prompt));refreshReplyBanner();
        composer.setText(ChatMessageReply.userText(item.prompt));composer.setSelection(composer.length());focusQueueDraft();
        updateQueueUi();startNextMessage();
    }
    private ChatSendQueue.Item cancellableBubble(TextView bubble){
        for(java.util.Map.Entry<ChatSendQueue.Item,TextView> entry:ui.pendingBubbles.entrySet())
            if(entry.getValue()==bubble&&ui.sendQueue.canCancelWaiting(entry.getKey()))return entry.getKey();
        return null;
    }
    private void confirmCancelWaiting(ChatSendQueue.Item item){
        if(!ui.sendQueue.canCancelWaiting(item)||!ui.id.equals(item.chatId))return;
        new EvaDialogBuilder().setTitle("Отменить отправку?").setDangerousPositive().setMessage("Это сообщение будет удалено из очереди. Текущая задача продолжится.")
            .setNegativeButton("Назад",null).setPositiveButton("Отменить отправку",(dialog,which)->{
                if(!ui.id.equals(item.chatId)||!ui.sendQueue.canCancelWaiting(item)){
                    Toast.makeText(this,"Сообщение уже выполняется.",Toast.LENGTH_SHORT).show();return;
                }
                try{if(!ui.sendQueue.discardWaiting(item,pendingDrafts))throw new IOException();}
                catch(Exception e){Toast.makeText(this,"Не удалось удалить сообщение. Повторите попытку.",Toast.LENGTH_LONG).show();return;}
                if(!item.imageDigest.isEmpty())try{imageDrafts.removeTurn(item.chatId,item.turnId);}catch(IOException ignored){}
                removeWaitingBubble(item);
                Toast.makeText(this,"Сообщение удалено из очереди",Toast.LENGTH_SHORT).show();
                updateQueueUi();startNextMessage();
            }).show();
    }
    private void confirmCancelQueue(){
        final ChatRuntime run=ui;
        if(!run.sendQueue.isPaused())return;
        new EvaDialogBuilder().setTitle("Отменить очередь?")
            .setMessage("Принятые запросы останутся в истории, неотправленные сообщения будут доступны по отдельности в чате.")
            .setNegativeButton("Назад",null).setPositiveButton("Отменить очередь",(dialog,which)->{
                if(ui!=run||!run.sendQueue.isPaused())return;
                java.util.List<ChatSendQueue.Item> cancelled=ui.sendQueue.clearPaused();
                for(ChatSendQueue.Item item:cancelled){
                    setPendingLabel(item,item.persisted?"Отменено":"Отменено · сохранено отдельно");
                    if(item.persisted&&!item.imageDigest.isEmpty())try{imageDrafts.removeTurn(item.chatId,item.turnId);}catch(IOException ignored){}
                    if(item.persisted&&!saveChatOutcome(item,"cancelled_turn"))Toast.makeText(this,"Не удалось сохранить статус отмены",Toast.LENGTH_LONG).show();
                    EvaTaskNotice.clear(getApplicationContext(),item.chatId,item.turnId);
                }
                for(View row:ui.pendingActions.values())ui.messages.removeView(row);
                ui.pendingActions.clear();ui.pendingBubbles.clear();ui.failedActivity.clear();ui.retryActivity.clear();updateQueueUi();refreshChat();
            }).show();
    }
    private void nameChatFromPrompt(String chat,String prompt){
        if(!catalog.needsTitle(chat))return;
        // Name the chat when the first real prompt is submitted or recovered,
        // without waiting for a model response or paying for a title request.
        if(catalog.applyGeneratedTitle(chat,ChatTitle.fromSubmittedPrompt(ChatMessageReply.userText(prompt)))){
            if(chat.equals(catalog.chatId()))updateChatTitles();
            renderHome();
        }
    }
    private TextView screen(String title,String eyebrow,String description){
        ScrollView scroll=new ScrollView(this);scroll.setFillViewport(true);scroll.setVerticalScrollBarEnabled(false);
        LinearLayout content=vertical();content.setPadding(0,dp(8),0,dp(12));scroll.addView(content);screens.add(scroll);pages.addView(scroll,new LinearLayout.LayoutParams(-1,-1));
        addScreenHeading(content,title.equals("Улей")?"Структура и связи":"Команда Евы",title);
        TextView state=label("Подключение…",14,MUTED);state.setPadding(dp(2),dp(4),dp(2),dp(10));content.addView(state);
        if(title.equals("Улей")||title.equals("Hive")){
            // Match the visible page language, not the phone's unrelated default locale.
            hiveMapEnglish=HiveDiagramModel.englishPage(title);
            LinearLayout mapPanel=section(content,hiveMapLabel("Карта Улья","Hive map"),1);
            hiveMapProject=heading(hiveMapLabel("Выбранный проект","Selected project"),15);
            mapPanel.addView(hiveMapProject);
            hiveMapCaption=label(hiveMapLabel("Получение карты…","Loading map…"),12,MUTED);
            mapPanel.addView(hiveMapCaption);
            hiveMap=new HiveCityDiagram(this,hiveMapEnglish);
            android.content.res.Configuration mapConfig=getResources().getConfiguration();
            int mapHeight=Math.max(220,Math.min(420,Math.min(mapConfig.screenWidthDp-24,(int)(mapConfig.screenHeightDp*.66f))));
            mapPanel.addView(hiveMap,new LinearLayout.LayoutParams(-1,dp(mapHeight)));
            LinearLayout zoomTools=new LinearLayout(this);
            Button zoomOut=action("−"),fitMap=action(hiveMapLabel("Вписать","Fit")),zoomIn=action("+");
            zoomOut.setContentDescription(hiveMapLabel("Уменьшить карту","Zoom out map"));
            zoomIn.setContentDescription(hiveMapLabel("Увеличить карту","Zoom in map"));
            fitMap.setContentDescription(hiveMapLabel("Вписать карту","Fit map"));
            zoomTools.addView(zoomOut,new LinearLayout.LayoutParams(0,-2,1));
            zoomTools.addView(fitMap,new LinearLayout.LayoutParams(0,-2,2));
            zoomTools.addView(zoomIn,new LinearLayout.LayoutParams(0,-2,1));
            mapPanel.addView(zoomTools);
            zoomOut.setOnClickListener(v->hiveMap.zoomBy(.8f));
            zoomIn.setOnClickListener(v->hiveMap.zoomBy(1.25f));
            fitMap.setOnClickListener(v->hiveMap.fit());
            TextView detail=label("",13,TEXT);detail.setPadding(dp(6),dp(8),dp(6),dp(8));detail.setBackground(compactGlass());
            mapPanel.addView(detail);hiveMap.bindDetails(detail,hiveMapCaption);
            TextView legend=label(hiveMapLabel("Золото — Королева · зелёный ободок — занятой агент","Gold — Queen · green ring — busy agent"),11,MUTED);
            mapPanel.addView(legend);
            hiveMap.bindChrome(zoomTools,legend,mapHeight);
            styleSection(mapPanel);
            showHiveMapProject();
            hiveRows=vertical();content.addView(hiveRows);
            addGroupHeading(content,"Рабочие пространства");
            LinearLayout projects=section(content,"Проекты",5);hiveProjects=label("Локальные проекты: "+catalog.projects().size(),14,0xffdbeafe);projects.addView(hiveProjects);
            Button open=action("Открыть проекты");projects.addView(open);open.setOnClickListener(v->openTab(0));styleSection(projects);stylePrimaryButton(open);
        }
        if(title.equals("Агенты")){
            agentRows=vertical();content.addView(agentRows);
        }
        return state;
    }
    // One workspace for schedules and their durable run history. The selected
    // run is an exact backend identity, never a title or a current-task guess.
    private LinearLayout taskRows,taskMetrics,taskListPane,taskDetailPane;
    private ScrollView taskScroll;
    private TextView taskProject,taskStatus,taskDetailStatus,taskDetailDuration;
    private Button taskRepairWakeups;
    private int taskGeneration,taskDetailGeneration,taskScrollY;
    private String selectedTaskRunId;
    private JSONObject taskSnapshot,taskDetailSnapshot;
    private boolean taskDetailBusy,scheduledChatSyncBusy,taskListBusy;
    private final Runnable taskListTick=()->refreshTasks();
    private String pendingScheduledChat="",pendingScheduledProject="",pendingScheduledTurn="";
    private final Runnable taskDetailTick=()->refreshTaskRunDetail(false);

    private boolean taskEnglish(){return "en".equals(java.util.Locale.getDefault().getLanguage());}
    private void addTasksPage(){
        taskScroll=new ScrollView(this);
        taskScroll.setVerticalScrollBarEnabled(false);
        screens.add(taskScroll);
        pages.addView(taskScroll,new LinearLayout.LayoutParams(-1,-1));
        LinearLayout content=vertical();
        content.setPadding(0,dp(8),0,dp(12));
        taskScroll.addView(content);
        taskListPane=vertical();content.addView(taskListPane);
        addScreenHeading(taskListPane,lr("Расписание Евы","Eva's schedule"),lr("Задачи","Tasks"));
        LinearLayout automation=section(taskListPane,lr("Автономные задачи","Scheduled tasks"),18);
        taskProject=label("",14,0xffb6cadd);automation.addView(taskProject);
        taskStatus=label("",12,MUTED);automation.addView(taskStatus);
        automation.addView(label(lr("Android запускает отдельные задачи по расписанию. Сеть и режим энергосбережения могут задержать запуск.","Android starts individual scheduled tasks. Connectivity and power-saving modes may delay them."),12,MUTED));
        LinearLayout actions=new LinearLayout(this);
        Button create=action(lr("Создать задачу","Create task")),refresh=action(lr("Обновить","Refresh"));
        actions.addView(create,new LinearLayout.LayoutParams(0,-2,2f));
        actions.addView(refresh,new LinearLayout.LayoutParams(0,-2,1f));
        automation.addView(actions);
        taskRepairWakeups=action(lr("Восстановить фоновый запуск","Restore background scheduling"));
        taskRepairWakeups.setVisibility(View.GONE);automation.addView(taskRepairWakeups);
        taskRepairWakeups.setOnClickListener(v->{
            taskRepairWakeups.setEnabled(false);
            hiveRequest("reconcile_wakeups",new JSONObject(),result->{taskRepairWakeups.setEnabled(true);refreshTasks();},()->taskRepairWakeups.setEnabled(true));
        });
        create.setOnClickListener(v->createHiveSchedule());
        refresh.setOnClickListener(v->refreshTasks());
        styleSection(automation);stylePrimaryButton(create);
        taskMetrics=new LinearLayout(this);taskMetrics.setVisibility(View.GONE);taskListPane.addView(taskMetrics);
        taskRows=vertical();taskListPane.addView(taskRows);
        taskDetailPane=vertical();taskDetailPane.setVisibility(View.GONE);content.addView(taskDetailPane);
    }
    private void refreshScheduledChatCatalog(){
        if(scheduledChatSyncBusy||isDestroyed()||isFinishing()||catalog==null)return;
        scheduledChatSyncBusy=true;
        fetchScheduledChatPage("",new HashSet<>(),0);
    }
    private void fetchScheduledChatPage(String after,HashSet<String> seen,int page){
        if(page>=100||!seen.add(after)){finishScheduledChatCatalog();return;}
        try{
            hiveRequest("scheduled_chats",new JSONObject().put("after",after),data->{
                applyScheduledChats(data);
                String next=data.optString("scheduled_chats_next","");
                if(HiveTaskHistory.validScheduledChatId(next)&&!seen.contains(next))
                    fetchScheduledChatPage(next,seen,page+1);
                else finishScheduledChatCatalog();
            },this::finishScheduledChatCatalog,false);
        }catch(JSONException invalid){finishScheduledChatCatalog();}
    }
    private void finishScheduledChatCatalog(){
        scheduledChatSyncBusy=false;
        if(pendingScheduledChat.isEmpty())return;
        String chat=pendingScheduledChat,project=pendingScheduledProject,turn=pendingScheduledTurn;
        pendingScheduledChat="";pendingScheduledProject="";pendingScheduledTurn="";
        if(currentPage!=MobileNavigation.TASKS)return;
        if(catalog.scheduledChat(chat)&&project.equals(catalog.projectForChat(chat)))openScheduledChat(project,chat,turn);
        else Toast.makeText(this,lr("Чат этого запуска пока недоступен. Обновите список задач.","The chat for this run is unavailable. Refresh tasks."),Toast.LENGTH_LONG).show();
    }
    private void applyScheduledChats(JSONObject snapshot){
        List<HiveTaskHistory.ScheduledChat> descriptors=HiveTaskHistory.scheduledChats(snapshot);
        if(descriptors.isEmpty())return;
        boolean changed=catalog.mergeScheduledChats(descriptors),recentChanged=false,observedChanged=false;
        List<String> previous=recentHomeIds();
        java.util.LinkedHashMap<String,Long> times=new java.util.LinkedHashMap<>();
        android.content.SharedPreferences prefs=getPreferences(0);
        android.content.SharedPreferences.Editor edit=prefs.edit();
        for(String id:previous)times.put(id,prefs.getLong("home_recent_at_"+id,0));
        for(HiveTaskHistory.ScheduledChat chat:descriptors){
            if(!catalog.scheduledChat(chat.id)||!chat.project.equals(catalog.projectForChat(chat.id)))continue;
            String observedKey="home_scheduled_at_"+chat.id;
            if(chat.updatedAt>prefs.getLong(observedKey,0L)){
                edit.putLong(observedKey,chat.updatedAt);observedChanged=true;
                if(!catalog.archivedChat(chat.id)&&chat.updatedAt>prefs.getLong("home_recent_at_"+chat.id,0L)){
                    times.put(chat.id,chat.updatedAt);edit.putLong("home_recent_at_"+chat.id,chat.updatedAt);recentChanged=true;
                }
            }
            ChatRuntime run=runtimeIfPresent(chat.id);
            if(run==null||run.historyLoading||chat.updatedAt<run.scheduledObservedAt)continue;
            boolean visible=updateForeground&&ui==run&&currentPage==0&&chatPane.getVisibility()==View.VISIBLE;
            boolean refresh=chat.shouldRefresh(run.scheduledObservedAt,run.scheduledRunning,visible,run.historyReady);
            boolean changedHistory=chat.updatedAt>run.scheduledObservedAt||chat.running!=run.scheduledRunning;
            run.scheduledObservedAt=chat.updatedAt;run.scheduledRunning=chat.running;
            if(refresh&&!run.working())refreshChat(true);
            else if(changedHistory&&!visible)run.historyReady=false;
        }
        if(recentChanged){
            List<String> updated=HomeChatIndex.mergeObserved(previous,times);
            edit.putString("home_recent_chats",new JSONArray(updated).toString());
            for(String old:times.keySet())if(!updated.contains(old))edit.remove("home_recent_at_"+old);
        }
        if(observedChanged||recentChanged)edit.apply();
        if((changed||recentChanged)&&currentPage==0&&homeScroll!=null&&homeScroll.getVisibility()==View.VISIBLE)renderHome();
    }
    private boolean openScheduledChat(String project,String chat,String turn){
        if(!HiveTaskHistory.validScheduledChatId(chat)||!catalog.scheduledChat(chat)||!project.equals(catalog.projectForChat(chat))){
            if(HiveTaskHistory.validScheduledChatId(chat)&&catalog.project(project)!=null&&currentPage==MobileNavigation.TASKS){
                pendingScheduledChat=chat;pendingScheduledProject=project;pendingScheduledTurn=turn;
                Toast.makeText(this,lr("Загрузка чата…","Loading chat…"),Toast.LENGTH_SHORT).show();refreshScheduledChatCatalog();
            }else Toast.makeText(this,lr("Чат этого запуска пока недоступен.","The chat for this run is unavailable."),Toast.LENGTH_LONG).show();
            return false;
        }
        if(catalog.archivedChat(chat)){
            Toast.makeText(this,lr("Чат в архиве. Восстановите его в списке чатов проекта.","The chat is archived. Restore it in the project chat list."),Toast.LENGTH_LONG).show();return false;
        }
        if(githubAccountBusy)return false;
        rememberDraft();catalog.selectProject(project);catalog.selectChat(chat);
        if(!chat.equals(catalog.chatId()))return false;
        ChatRuntime target=runtimeFor(chat);
        target.scheduledAnchor=HiveTaskHistory.validTurnId(turn)?turn:"";
        target.scheduledHistoryScroll=-1;
        restoreDraft();selectPage(0);showSelectedChat();return true;
    }
    private void refreshTasks(){
        if(taskRows==null||currentPage!=MobileNavigation.TASKS)return;
        if(selectedTaskRunId!=null){refreshTaskRunDetail();return;}
        if(taskListBusy)return;
        coreHandler.removeCallbacks(taskListTick);taskListBusy=true;
        int generation=++taskGeneration;
        ChatCatalog.Item active=catalog.activeProject();
        taskProject.setText(lr("Проект для новых задач","Project for new tasks")+" · "+(active==null?"—":active.name));
        taskStatus.setText(lr("Обновление…","Refreshing…"));
        hiveRequest("list",new JSONObject(),data->{
            taskListBusy=false;
            if(generation!=taskGeneration||currentPage!=MobileNavigation.TASKS)return;
            if(data.optJSONArray("schedules")==null||data.optJSONArray("runs")==null){
                taskStatus.setText(lr("Состояние недоступно","Status unavailable"));scheduleTaskListRefresh();return;
            }
            boolean changed=taskSnapshot==null||!taskSnapshot.toString().equals(data.toString());
            taskSnapshot=data;applyScheduledChats(data);
            if(selectedTaskRunId==null&&changed){
                int y=taskScroll.getScrollY();renderTasks(data);
                taskScroll.post(()->{if(selectedTaskRunId==null)taskScroll.scrollTo(0,y);});
            }
            boolean needsWakeups=HiveJobService.enabledScheduleCount(data)>0&&Boolean.FALSE.equals(data.opt("wakeups_registered"));
            taskRepairWakeups.setVisibility(needsWakeups?View.VISIBLE:View.GONE);
            taskStatus.setText(needsWakeups?lr("Фоновый запуск не зарегистрирован в Android.","Background scheduling is not registered in Android."):
                lr("Обновлено","Updated")+" · "+hiveTime(System.currentTimeMillis()));
            scheduleTaskListRefresh();
        },()->{taskListBusy=false;if(generation==taskGeneration&&currentPage==MobileNavigation.TASKS){
            taskStatus.setText(lr("Не удалось обновить. Показаны последние доступные данные.","Refresh failed. Showing the last available data."));scheduleTaskListRefresh();
        }},false);
    }
    private void scheduleTaskListRefresh(){
        coreHandler.removeCallbacks(taskListTick);
        if(updateForeground&&currentPage==MobileNavigation.TASKS&&selectedTaskRunId==null)coreHandler.postDelayed(taskListTick,10000L);
    }
    private String taskTitle(JSONObject definition){
        String title=definition==null?"":definition.optString("task","").trim();
        return title.isEmpty()?lr("Задача без сохранённого названия","Task without a saved title"):title;
    }
    private String taskProjectLabel(JSONObject definition){
        if(definition==null)return lr("Проект не указан","Project not recorded");
        String id=definition.optString("project","");
        for(ChatCatalog.Item item:catalog.projects())if(item.id.equals(id))return item.name;
        return id.isEmpty()?lr("Проект не указан","Project not recorded"):lr("Проект недоступен","Project unavailable");
    }
    private String taskModelLabel(JSONObject definition){
        if(definition==null)return "";
        String provider=definition.optString("provider",""),model=definition.optString("model","");
        for(RouterProvider route:RouterProvider.values())if(route.id.equals(provider)){provider=route.title;break;}
        return provider.isEmpty()?model:model.isEmpty()?provider:provider+" · "+model;
    }
    private int taskRunColor(String state){
        switch(state){
            case "completed":return 0xff80dfb4;
            case "blocked":case "failed":return 0xffffd18c;
            case "running":case "starting":case "queued":return 0xff84d7fb;
            default:return MUTED;
        }
    }
    private String taskRunTiming(JSONObject run){
        long start=run.optLong("started_at_ms",0),last=run.optLong("last_event_at_ms",0);
        String state=run.optString("state","");
        String when=start>0?hiveTime(start):last>0?hiveTime(last):lr("Время не сохранено","Time not recorded");
        if(start>0&&(HiveTaskHistory.active(state)||last>=start)){
            long end=HiveTaskHistory.active(state)?Math.max(start,System.currentTimeMillis()):last;
            long seconds=Math.max(0,end-start)/1000L;
            when+=" · "+seconds/60+lr(" мин "," min ")+seconds%60+lr(" с"," s");
        }
        return when;
    }
    private void renderTasks(JSONObject data){
        JSONArray schedules=data.optJSONArray("schedules"),runs=data.optJSONArray("runs");
        if(schedules==null||runs==null)return;
        taskRows.removeAllViews();
        java.util.List<HiveTaskHistory.Group> groups=HiveTaskHistory.groups(schedules,runs);
        int enabled=0,paused=0;java.util.List<JSONObject> legacyRuns=new ArrayList<>();
        for(HiveTaskHistory.Group group:groups){
            if(group.schedule!=null){
                if(group.schedule.optBoolean("enabled"))enabled++;else paused++;
            }
            for(JSONObject run:group.runs)if(HiveTaskHistory.runChatId(run).isEmpty()&&HiveTaskHistory.terminal(run.optString("state","")))legacyRuns.add(run);
        }
        taskMetrics.removeAllViews();
        addHiveMetric(taskMetrics,lr("Включено","Enabled"),enabled);
        addHiveMetric(taskMetrics,lr("На паузе","Paused"),paused);
        taskMetrics.setVisibility(View.VISIBLE);
        if(enabled+paused==0){
            TextView hint=label(lr("Здесь появятся автономные задачи.","Your scheduled tasks will appear here."),14,0xffb6cadd);
            hint.setPadding(dp(2),dp(10),dp(2),dp(10));taskRows.addView(hint);
        }else addGroupHeading(taskRows,lr("Все проекты","All projects")+" · "+(enabled+paused));
        for(HiveTaskHistory.Group group:groups){
            JSONObject schedule=group.schedule,definition=group.definition();
            if(schedule==null)continue; // retained legacy records are diagnostics, not another task list
            boolean on=schedule.optBoolean("enabled");
            LinearLayout card=section(taskRows,taskTitle(definition),18);
            TextView title=(TextView)card.getChildAt(0);title.setMaxLines(3);title.setEllipsize(android.text.TextUtils.TruncateAt.END);
            TextView status=label(schedule==null?lr("Расписание удалено","Schedule removed"):on?lr("Включено","Enabled"):lr("На паузе","Paused"),13,schedule==null?MUTED:on?0xff80dfb4:0xffffd18c);
            card.addView(status);
            if(schedule!=null&&definition==null)card.addView(label(lr("Настройки задачи повреждены или недоступны.","Task settings are damaged or unavailable."),12,0xffffd18c));
            String model=taskModelLabel(definition);card.addView(label(taskProjectLabel(definition)+(model.isEmpty()?"":" · "+model),12,0xffb6cadd));
            if(schedule!=null&&definition!=null)addTaskProviderLimits(card,definition,data.optJSONArray("provider_limits"));
            String interval=definition==null?"":HiveTaskHistory.interval(definition.optLong("interval_ms",0),taskEnglish());
            if(!interval.isEmpty())card.addView(label(interval,12,MUTED));
            if(on){
                long next=schedule.optLong("next_cycle_at_ms",0);
                if(next>0)card.addView(label(lr("По расписанию","Scheduled for")+" · "+hiveTime(next),13,0xffdbeafe));
            }
            String mode=HiveTaskHistory.chatMode(definition);
            card.addView(label(HiveTaskHistory.chatModeLabel(mode,taskEnglish()),12,MUTED));
            JSONObject latest=group.runs.isEmpty()?null:group.runs.get(0);
            if(latest==null)card.addView(label(lr("Запусков пока нет","No runs yet"),12,MUTED));
            else{
                String state=latest.optString("state","");
                card.addView(label(lr("Последний запуск","Last run")+" · "+HiveTaskHistory.status(state,taskEnglish())+" · "+taskRunTiming(latest),13,taskRunColor(state)));
                if(HiveTaskHistory.active(state)&&latest.optString("id","").equals(data.optString("active_run",""))){
                    String phase=HiveTaskHistory.activePhase(data.optString("active_phase",""),taskEnglish());
                    if(!phase.isEmpty())card.addView(label(phase,12,MUTED));
                }
                String reason=HiveTaskHistory.stopReason(latest,taskEnglish());
                if(reason.isEmpty()&&latest.optJSONObject("outcome")!=null)
                    reason=HiveTaskHistory.errorDescription(latest.optJSONObject("outcome").optString("error",""),taskEnglish());
                if(!reason.isEmpty())card.addView(label(reason,12,0xffffd18c));
            }
            HiveTaskHistory.ChatTarget target=HiveTaskHistory.preferredChat(group);
            if(target!=null){
                Button open=action(HiveTaskHistory.SHARED.equals(mode)?lr("Открыть чат задачи","Open task chat"):lr("Открыть последний чат","Open latest chat"));
                open.setContentDescription(open.getText()+" · "+taskTitle(definition));stylePrimaryButton(open);card.addView(open);
                open.setOnClickListener(v->openScheduledChat(target.project,target.id,target.turn));
            }else if(!HiveTaskHistory.HISTORY_ONLY.equals(mode)&&!mode.isEmpty()){
                card.addView(label(lr("Чат появится после первого запуска в выбранном режиме.","A chat will appear after the first run in the selected mode."),12,MUTED));
            }
            addTaskScheduleControls(card,schedule,latest);
            styleSection(card);
        }
        if(!legacyRuns.isEmpty()){
            Button diagnostics=action(lr("Диагностика запусков без чатов","Diagnostics for runs without chats"));taskRows.addView(diagnostics);
            diagnostics.setOnClickListener(v->showLegacyRunDiagnostics(legacyRuns));
        }
    }
    private void showLegacyRunDiagnostics(List<JSONObject> runs){
        LinearLayout content=vertical();content.setPadding(dp(16),dp(8),dp(16),dp(8));
        content.addView(label(lr("У этих запусков нет сохранённого чата. Записи доступны только для диагностики.","These runs have no saved chat. Records are available for diagnostics only."),13,MUTED));
        EvaDialog dialog=new EvaDialogBuilder().setTitle(lr("Диагностика","Diagnostics")).setView(content)
            .setNegativeButton(lr("Закрыть","Close"),null).create();
        for(JSONObject run:runs){
            String id=run.optString("id","");if(id.isEmpty())continue;
            Button open=action(HiveTaskHistory.titlePreview(taskTitle(run.optJSONObject("definition")))+" · "+HiveTaskHistory.status(run.optString("state",""),taskEnglish())+"\n"+taskRunTiming(run));
            open.setMaxLines(3);content.addView(open);open.setOnClickListener(v->{dialog.dismiss();openTaskRunDetail(id);});
        }
        dialog.show();
    }
    // Observed model-wide limits remain advisory: the projection has no
    // selected credential identity. Show them alongside the scheduled model,
    // never on the Hive map and never as an authorization or guaranteed quota.
    private void addTaskProviderLimits(LinearLayout card,JSONObject definition,JSONArray limits){
        String model=definition.optString("model","");
        if(model.isEmpty()||limits==null)return;
        JSONObject matched=null;int matches=0;
        for(int i=0;i<limits.length();i++){
            JSONObject row=limits.optJSONObject(i);
            if(row!=null&&model.equals(row.optString("model"))){matched=row;matches++;}
        }
        JSONArray windows=matches==1?matched.optJSONArray("windows"):null;
        if(windows==null||windows.length()==0)return;
        card.addView(label(lr("Наблюдаемые лимиты модели · ключ не подтверждён","Observed model limits · key not confirmed"),12,MUTED));
        for(int i=0;i<windows.length();i++){
            JSONObject w=windows.optJSONObject(i);if(w==null)continue;
            card.addView(label(w.optString("kind").toUpperCase(java.util.Locale.ROOT)+" · "+w.optLong("remaining")+"/"+w.optLong("limit")+
                (w.optLong("reset_at_ms",0)>0?" · "+hiveTime(w.optLong("reset_at_ms",0)):"")+
                ("provider".equals(w.optString("source"))?"":lr(" · оценка"," · estimate")),12,0xffb6cadd));
        }
    }
    private void addTaskScheduleControls(LinearLayout card,JSONObject schedule,JSONObject latest){
        final String id=schedule.optString("id","");
        if(id.isEmpty())return;
        boolean on=schedule.optBoolean("enabled");
        JSONObject outcome=latest==null?null:latest.optJSONObject("outcome");
        boolean uncertain=outcome!=null&&"publication_uncertain_check_github".equals(outcome.optString("error",""));
        LinearLayout actions=new LinearLayout(this);card.addView(actions);
        Button toggle=action(on?lr("Пауза и стоп","Pause and stop"):lr("Продолжить","Resume"));
        actions.addView(toggle,new LinearLayout.LayoutParams(0,-2,1f));
        Button settings=action(lr("Настройки","Settings"));actions.addView(settings,new LinearLayout.LayoutParams(0,-2,1f));
        settings.setEnabled(schedule.optJSONObject("definition")!=null);
        settings.setOnClickListener(v->editHiveChatMode(schedule));
        toggle.setEnabled(on||schedule.optJSONObject("definition")!=null);
        toggle.setOnClickListener(v->{
            Runnable change=()->{
                toggle.setEnabled(false);
                try{hiveRequest("enable",new JSONObject().put("id",id).put("enabled",!on).put("confirmed_publication",!on&&uncertain),result->{
                    toggle.setEnabled(true);refreshTasks();
                },()->toggle.setEnabled(true));}catch(JSONException e){toggle.setEnabled(true);}
            };
            if(!on&&uncertain)new EvaDialogBuilder().setTitle(lr("Проверили результат в GitHub?","Checked the result on GitHub?"))
                .setMessage(lr("Не запускайте новый цикл, пока не подтвердите предыдущую публикацию.","Do not start a new cycle until you have verified the previous publication."))
                .setNegativeButton(lr("Отмена","Cancel"),null).setPositiveButton(lr("Продолжить","Continue"),(d,w)->change.run()).show();
            else change.run();
        });
        if(!on){
            Button remove=action(lr("Удалить расписание","Remove schedule"));card.addView(remove);
            remove.setOnClickListener(v->new EvaDialogBuilder().setTitle(lr("Удалить расписание?","Remove schedule?")).setDangerousPositive()
                .setMessage(lr("История запусков сохранится.","Run history will be kept.")).setNegativeButton(lr("Отмена","Cancel"),null)
                .setPositiveButton(lr("Удалить","Remove"),(d,w)->{
                    remove.setEnabled(false);
                    try{hiveRequest("delete",new JSONObject().put("id",id),result->{remove.setEnabled(true);refreshTasks();},()->remove.setEnabled(true));}
                    catch(JSONException e){remove.setEnabled(true);}
                }).show());
        }
    }
    private void openTaskRunDetail(String runId){
        if(runId==null||runId.isEmpty()||taskDetailPane==null||currentPage!=MobileNavigation.TASKS)return;
        if(selectedTaskRunId==null)taskScrollY=taskScroll.getScrollY();
        coreHandler.removeCallbacks(taskListTick);coreHandler.removeCallbacks(taskDetailTick);
        selectedTaskRunId=runId;taskDetailGeneration++;taskDetailBusy=false;taskDetailSnapshot=null;
        taskListPane.setVisibility(View.GONE);taskDetailPane.setVisibility(View.VISIBLE);
        renderTaskDetailHeader();
        taskDetailPane.addView(label(lr("Загрузка истории…","Loading history…"),14,MUTED));
        taskScroll.post(()->taskScroll.scrollTo(0,0));refreshTaskRunDetail();
    }
    private void closeTaskRunDetail(boolean reload){
        if(selectedTaskRunId==null)return;
        coreHandler.removeCallbacks(taskDetailTick);
        selectedTaskRunId=null;taskDetailGeneration++;taskDetailBusy=false;taskDetailSnapshot=null;
        taskDetailPane.setVisibility(View.GONE);taskListPane.setVisibility(View.VISIBLE);
        taskDetailPane.removeAllViews();
        if(taskSnapshot!=null)renderTasks(taskSnapshot);
        final int y=taskScrollY;taskScroll.post(()->taskScroll.scrollTo(0,y));
        if(reload)refreshTasks();
    }
    private void renderTaskDetailHeader(){
        taskDetailPane.removeAllViews();taskDetailDuration=null;
        LinearLayout bar=new LinearLayout(this);bar.setGravity(Gravity.CENTER_VERTICAL);taskDetailPane.addView(bar);
        Button back=action(lr("‹ Задачи","‹ Tasks")),refresh=action(lr("Обновить","Refresh"));
        bar.addView(back,new LinearLayout.LayoutParams(0,-2,1f));bar.addView(refresh,new LinearLayout.LayoutParams(0,-2,1f));
        back.setOnClickListener(v->closeTaskRunDetail(true));refresh.setOnClickListener(v->refreshTaskRunDetail());
        addScreenHeading(taskDetailPane,lr("Данные выбранного запуска","Selected run data"),lr("История запуска","Run history"));
        taskDetailStatus=label("",12,MUTED);taskDetailPane.addView(taskDetailStatus);
    }
    private void refreshTaskRunDetail(){refreshTaskRunDetail(true);}
    private void scheduleTaskDetailRefresh(long delay){
        coreHandler.removeCallbacks(taskDetailTick);
        if(!isDestroyed()&&!isFinishing()&&HiveTaskHistory.shouldPoll(updateForeground,currentPage==MobileNavigation.TASKS,selectedTaskRunId,taskDetailSnapshot))
            coreHandler.postDelayed(taskDetailTick,delay);
    }
    private void refreshTaskRunDetail(boolean manual){
        final String id=selectedTaskRunId;
        if(id==null||currentPage!=MobileNavigation.TASKS||taskDetailBusy||(!manual&&!updateForeground))return;
        coreHandler.removeCallbacks(taskDetailTick);
        final int generation=++taskDetailGeneration;taskDetailBusy=true;
        if(manual&&taskDetailStatus!=null)taskDetailStatus.setText(lr("Обновление…","Refreshing…"));
        try{hiveRequest("run_history",new JSONObject().put("id",id),run->{
            if(currentPage!=MobileNavigation.TASKS||generation!=taskDetailGeneration||!id.equals(selectedTaskRunId))return;
            taskDetailBusy=false;
            if(!HiveTaskHistory.exactRun(run,id)){taskRunRefreshFailed();return;}
            // Avoid rebuilding an unchanged detail view and preserve the reader's scroll.
            if(taskDetailSnapshot==null||!taskDetailSnapshot.toString().equals(run.toString())){
                int y=taskScroll.getScrollY();taskDetailSnapshot=run;renderTaskRunDetail(run);
                taskScroll.post(()->{if(generation==taskDetailGeneration&&id.equals(selectedTaskRunId))taskScroll.scrollTo(0,y);});
            }
            refreshTaskDetailDuration(run);
            taskDetailStatus.setText((HiveTaskHistory.liveActivity(run)?lr("В реальном времени","Live activity"):lr("Обновлено","Updated"))+" · "+hiveTime(System.currentTimeMillis()));
            scheduleTaskDetailRefresh(5000L);
        },()->{if(generation==taskDetailGeneration&&id.equals(selectedTaskRunId)&&currentPage==MobileNavigation.TASKS){taskDetailBusy=false;taskRunRefreshFailed();}},false);}
        catch(JSONException invalid){taskDetailBusy=false;taskRunRefreshFailed();}
    }
    private void taskRunRefreshFailed(){
        if(taskDetailSnapshot==null)showTaskRunUnavailable();
        else{
            taskDetailStatus.setText(lr("Обновить не удалось. Показаны последние данные.","Refresh failed. Showing the last available data."));
            scheduleTaskDetailRefresh(10000L);
        }
    }
    private void showTaskRunUnavailable(){
        renderTaskDetailHeader();
        taskDetailPane.addView(label(lr("История этого запуска недоступна. Повторите обновление.","History for this exact run is unavailable. Try refreshing."),14,MUTED));
    }
    private void refreshTaskDetailDuration(JSONObject run){
        if(taskDetailDuration==null)return;
        long start=run.optLong("started_at_ms",0),last=run.optLong("last_event_at_ms",0);
        String state=run.optString("state","");
        if(start>0&&(HiveTaskHistory.active(state)||last>=start)){
            long elapsed=Math.max(0,(HiveTaskHistory.active(state)?System.currentTimeMillis():last)-start)/1000L;
            taskDetailDuration.setText(lr("Длительность","Duration")+" · "+elapsed/60+lr(" мин "," min ")+elapsed%60+lr(" с"," s"));
        }
    }
    private void renderTaskRunDetail(JSONObject run){
        renderTaskDetailHeader();
        JSONObject def=run.optJSONObject("definition"),outcome=run.optJSONObject("outcome");
        String state=run.optString("state","");
        LinearLayout summary=section(taskDetailPane,HiveTaskHistory.titlePreview(taskTitle(def)),18);
        String fullPrompt=taskTitle(def);
        if(!HiveTaskHistory.titlePreview(fullPrompt).equals(fullPrompt)){
            Button reveal=action(lr("Показать полный текст задачи","Show full task text"));summary.addView(reveal);
            TextView prompt=label(fullPrompt,13,MUTED);prompt.setTextIsSelectable(true);prompt.setVisibility(View.GONE);summary.addView(prompt);
            reveal.setOnClickListener(v->{boolean open=prompt.getVisibility()!=View.VISIBLE;prompt.setVisibility(open?View.VISIBLE:View.GONE);reveal.setText(open?lr("Скрыть текст задачи","Hide task text"):lr("Показать полный текст задачи","Show full task text"));});
        }
        TextView status=heading(HiveTaskHistory.status(state,taskEnglish()),20);status.setTextColor(taskRunColor(state));summary.addView(status);
        summary.addView(label(taskProjectLabel(def),14,TEXT));
        String model=taskModelLabel(def);
        if(!model.isEmpty())summary.addView(label(model,13,MUTED));
        if(def!=null&&!def.optString("repository","").isEmpty())
            summary.addView(label(def.optString("repository")+(def.optString("branch","").isEmpty()?"":" · "+def.optString("branch")),12,MUTED));
        long start=run.optLong("started_at_ms",0),last=run.optLong("last_event_at_ms",0);
        if(start>0)summary.addView(label(lr("Начало","Started")+" · "+hiveTime(start),13,TEXT));
        if(last>0)summary.addView(label((HiveTaskHistory.terminal(state)?lr("Последняя отметка завершения","Last recorded completion"):lr("Последняя отметка","Last recorded activity"))+" · "+hiveTime(last),13,MUTED));
        if(start>0&&(HiveTaskHistory.active(state)||last>=start)){
            taskDetailDuration=label("",12,MUTED);summary.addView(taskDetailDuration);
            refreshTaskDetailDuration(run);
        }
        if(HiveTaskHistory.liveActivity(run)){
            String phase=HiveTaskHistory.activePhase(run.optString("active_phase",""),taskEnglish());
            if(!phase.isEmpty())summary.addView(label(phase,13,TEXT));
        }
        styleSection(summary);
        if(outcome!=null){
            String result=outcome.optString("result",""),error=HiveTaskHistory.stopReason(run,taskEnglish());
            if(error.isEmpty())error=HiveTaskHistory.errorDescription(outcome.optString("error",""),taskEnglish());
            if(!result.isEmpty()||!error.isEmpty()){
                LinearLayout resultCard=section(taskDetailPane,lr("Результат запуска","Run outcome"),6);
                if(!error.isEmpty())resultCard.addView(label(error,14,0xffffd18c));
                if(!result.isEmpty()){TextView body=label(result,15,TEXT);body.setTextIsSelectable(true);resultCard.addView(body);}
                styleSection(resultCard);
            }
        }
        addTaskPublicationDetail(run);
        LinearLayout activity=section(taskDetailPane,lr("Журнал действий","Activity history"),10);
        JSONObject history=run.optJSONObject("activity");
        JSONArray events=history==null?null:history.optJSONArray("events");
        if(HiveTaskHistory.liveActivity(run))activity.addView(label(lr("Текущие действия. Журнал сохраняется в конце запуска.","Live observations. The journal is saved after the run."),12,MUTED));
        if(events==null)activity.addView(label(HiveTaskHistory.active(state)?
            lr("Журнал ещё не сохранён. Сейчас доступен только подтверждённый статус запуска.","The journal has not been saved yet. Only the recorded run status is available."):
            lr("Подробный журнал для этого запуска не сохранён.","A detailed journal was not saved for this run."),13,MUTED));
        else{
            if(events.length()==0)activity.addView(label(HiveTaskHistory.liveActivity(run)?lr("Действий пока не получено.","No observations yet."):lr("Сохранённых действий нет.","No recorded actions."),13,MUTED));
            for(int i=0;i<events.length();i++){
                JSONObject event=events.optJSONObject(i);if(event==null)continue;
                TextView name=label(HiveTaskHistory.activityLabel(event,taskEnglish()),14,TEXT);name.setPadding(0,dp(7),0,dp(2));activity.addView(name);
                long at=event.optLong("at_ms",0);
                if(at>0)activity.addView(label(hiveTime(at),11,MUTED));
            }
            JSONObject metrics=history.optJSONObject("metrics");
            if(metrics!=null){
                long modelRequests=metrics.optLong("task_metric_model_requests",-1),toolCalls=metrics.optLong("task_metric_tool_calls",-1);
                if(modelRequests>=0)activity.addView(label(lr("Запросы к модели","Model requests")+" · "+modelRequests,12,MUTED));
                if(metrics.optLong("provider_rate_retry_attempt",0)>0)activity.addView(label(lr("Дополнительные попытки после лимита","Additional rate-limit retries")+" · "+metrics.optLong("provider_rate_retry_attempt"),12,MUTED));
                if(toolCalls>=0)activity.addView(label(lr("Вызовы инструментов","Tool calls")+" · "+toolCalls,12,MUTED));
                long input=metrics.optLong("task_metric_input_tokens",-1),output=metrics.optLong("task_metric_output_tokens",-1),cached=metrics.optLong("task_metric_cached_tokens",-1),elapsed=metrics.optLong("task_metric_elapsed_ms",-1);
                if(input>=0)activity.addView(label(lr("Входящие токены","Input tokens")+" · "+input,12,MUTED));
                if(output>=0)activity.addView(label(lr("Исходящие токены","Output tokens")+" · "+output,12,MUTED));
                if(cached>=0)activity.addView(label(lr("Токены кеша","Cached tokens")+" · "+cached,12,MUTED));
                if(elapsed>=0)activity.addView(label(lr("Время агента","Agent elapsed")+" · "+String.format(java.util.Locale.ROOT,"%.1f",elapsed/1000.0)+" "+lr("с","s"),12,MUTED));
            }
            String stop=history.optString("stop_reason","");
            String explanation="";
            switch(stop){
                case "stalled":explanation=lr("Нет подтверждённого прогресса","No confirmed progress");break;
                case "calls":explanation=lr("Лимит вызовов","Call limit");break;
                case "rounds":explanation=lr("Лимит итераций","Iteration limit");break;
                case "output":explanation=lr("Лимит ответа","Output limit");break;
            }
            if(!explanation.isEmpty())activity.addView(label(lr("Причина остановки","Stop reason")+" · "+explanation,12,0xffffd18c));
            long omitted=history.optLong("omitted",0);
            if(omitted>0)activity.addView(label(lr("Не сохранено действий: ","Actions omitted: ")+omitted,12,MUTED));
        }
        styleSection(activity);
    }
    private void addTaskPublicationDetail(JSONObject run){
        JSONObject receipt=run.optJSONObject("publication");
        boolean intent=run.optBoolean("publication_intent",false);
        if(!intent&&receipt==null)return;
        LinearLayout card=section(taskDetailPane,lr("Публикация","Publication"),12);
        if(receipt==null)card.addView(label(lr("Нет подтверждённой записи публикации.","No confirmed publication receipt."),13,0xffffd18c));
        else{
            String sha=receipt.optString("sha",""),branch=receipt.optString("branch","");
            if(sha.matches("[a-fA-F0-9]{40,64}"))card.addView(label(lr("Коммит","Commit")+" · "+sha.substring(0,12),14,TEXT));
            if(!branch.isEmpty())card.addView(label(lr("Ветка","Branch")+" · "+branch,13,MUTED));
            boolean verified=receipt.optBoolean("readback_verified",false);
            card.addView(label(verified?lr("Изменённые файлы проверены","Changed files verified"):lr("Проверка файлов не подтверждена","File verification not confirmed"),13,verified?0xff80dfb4:0xffffd18c));
            int files=receipt.optInt("verified_files",-1);
            if(verified&&files>=0)card.addView(label(lr("Проверено файлов","Files verified")+" · "+files,12,MUTED));
            String ci=receipt.optString("ci_state","");
            card.addView(label("CI · "+("success".equals(ci)||"passed".equals(ci)?lr("прошёл","passed"):"failed".equals(ci)||"failure".equals(ci)?lr("ошибка","failed"):lr("не подтверждён","not confirmed")),13,MUTED));
        }
        styleSection(card);
    }
    private Spinner hiveChatModeSelector(LinearLayout form,String selected){
        TextView heading=label(lr("Чаты автономной задачи","Scheduled task chats"),13,MUTED);form.addView(heading);
        Spinner mode=evaSpinner();
        mode.setAdapter(pickerAdapter(java.util.Arrays.asList(
            HiveTaskHistory.chatModeLabel(HiveTaskHistory.NEW_PER_RUN,taskEnglish()),
            HiveTaskHistory.chatModeLabel(HiveTaskHistory.SHARED,taskEnglish()))));
        mode.setSelection(HiveTaskHistory.chatModePosition(selected));mode.setContentDescription(heading.getText());form.addView(mode);
        form.addView(label(lr("Новый чат сохраняет каждый запуск отдельно. Один чат появляется при первом запуске и затем хранит остальные запуски вместе.","A new chat keeps each run separate. One chat is created on the first run and then keeps subsequent runs together."),12,MUTED));
        return mode;
    }
    private void editHiveChatMode(JSONObject schedule){
        String id=schedule.optString("id","");JSONObject definition=schedule.optJSONObject("definition");
        if(id.isEmpty()||definition==null)return;
        LinearLayout form=vertical();form.setPadding(dp(20),dp(8),dp(20),dp(8));
        form.addView(label(HiveTaskHistory.titlePreview(taskTitle(definition)),14,TEXT));
        Spinner mode=hiveChatModeSelector(form,HiveTaskHistory.chatMode(definition));
        form.addView(label(lr("Изменение применяется только к будущим запускам. Старые чаты сохраняются.","Changes apply only to future runs. Existing chats are kept."),12,MUTED));
        EvaDialog dialog=new EvaDialogBuilder().setTitle(lr("Настройки задачи","Task settings")).setView(form)
            .setNegativeButton(lr("Отмена","Cancel"),null).setPositiveButton(lr("Сохранить","Save"),null).create();
        dialog.show();Button save=dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE);
        save.setOnClickListener(v->{
            String selected=HiveTaskHistory.selectedChatMode(mode.getSelectedItemPosition());
            if(selected.isEmpty())return;
            try{
                save.setEnabled(false);
                hiveRequest("set_chat_mode",new JSONObject().put("id",id).put("chat_mode",selected),result->{
                    if(result.optBoolean("saved",false)){dialog.dismiss();refreshTasks();}
                    else{save.setEnabled(true);Toast.makeText(this,lr("Не удалось сохранить режим. Повторите попытку.","Could not save chat mode. Try again."),Toast.LENGTH_LONG).show();}
                },()->save.setEnabled(true));
            }catch(JSONException invalid){save.setEnabled(true);}
        });
    }
    private void createHiveSchedule(){
        ChatCatalog.Item project=catalog.activeProject();
        if(project==null){Toast.makeText(this,lr("Выберите проект","Select a project"),Toast.LENGTH_LONG).show();return;}
        ArrayList<RouterProvider> routes=new ArrayList<>();ArrayList<String> routeLabels=new ArrayList<>();
        for(RouterProvider route:RouterProvider.values())if(ProviderSecret.isSaved(this,route)){routes.add(route);routeLabels.add(route.title);}
        if(routes.isEmpty()){Toast.makeText(this,lr("Сначала подключите провайдера в настройках","Connect a provider in Settings first"),Toast.LENGTH_LONG).show();return;}
        LinearLayout form=vertical();form.setPadding(dp(20),dp(8),dp(20),dp(8));
        form.addView(label(project.name,13,MUTED));
        int initial=routes.indexOf(providerSelection.chat());if(initial<0)initial=0;
        final RouterProvider initialRoute=routes.get(initial);
        HiveScheduleModels selection=new HiveScheduleModels(initialRoute,getPreferences(0).getString(initialRoute.modelPref(),""));
        form.addView(label(lr("Провайдер","Provider"),13,MUTED));
        Spinner hiveProvider=evaSpinner();hiveProvider.setAdapter(pickerAdapter(routeLabels));hiveProvider.setSelection(initial);form.addView(hiveProvider);
        form.addView(label(lr("Модель","Model"),13,MUTED));
        LinearLayout modelRow=new LinearLayout(this);modelRow.setGravity(Gravity.CENTER_VERTICAL);form.addView(modelRow);
        Spinner hiveModel=evaSpinner();modelRow.addView(hiveModel,new LinearLayout.LayoutParams(0,-2,1));
        Button reloadModels=iconAction("↻",lr("Обновить модели","Refresh models"));modelRow.addView(reloadModels,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
        TextView catalogHint=label("",12,MUTED);form.addView(catalogHint);
        java.util.function.Consumer<String> renderModels=preferred->{
            ArrayList<String> labels=new ArrayList<>();
            for(String id:selection.ids())labels.add(id.isEmpty()?lr("Выберите модель","Select model"):id+(selection.free(id)?" · "+lr("Бесплатная","Free"):""));
            hiveModel.setAdapter(pickerAdapter(labels));hiveModel.setSelection(selection.position(preferred));
        };
        renderModels.accept(getPreferences(0).getString(initialRoute.modelPref(),""));
        Runnable refreshModels=()->{
            final RouterProvider route=selection.provider();final int request=selection.begin();
            final String keySlot=route==RouterProvider.LITEROUTER?LiteRouterKeys.selected(this):"";
            final String keyRevision=route==RouterProvider.LITEROUTER?LiteRouterKeys.revision(this,keySlot):"";
            if(!tlsVerifierReady||!ProviderSecret.isSaved(this,route)){catalogHint.setText(lr("Каталог недоступен. Проверьте подключение.","Catalog unavailable. Check your connection."));return;}
            reloadModels.setEnabled(false);catalogHint.setText(lr("Загрузка моделей…","Loading models…"));
            new Thread(()->{
                ArrayList<String> ids=new ArrayList<>();HashSet<String> free=new HashSet<>();boolean loaded=false;
                try{
                    String response=NativeBridge.modelCatalog(route.id,route==RouterProvider.LITEROUTER?LiteRouterKeys.load(this,keySlot):ProviderSecret.load(this,route));
                    if(response!=null&&response.startsWith("OK\n")){
                        JSONArray data=new JSONArray(response.substring(3));
                        for(int i=0;i<data.length();i++){
                            JSONObject item=data.getJSONObject(i);String id=item.getString("id");ids.add(id);
                            if(item.optBoolean("free_hint"))free.add(id);
                        }
                        loaded=true;
                    }
                }catch(Exception|LinkageError ignored){}
                final boolean ok=loaded;
                runOnUiThread(()->{
                    if(isDestroyed()||isFinishing()||!form.isAttachedToWindow()||!selection.current(route,request))return;
                    reloadModels.setEnabled(true);
                    if(route==RouterProvider.LITEROUTER&&(!keySlot.equals(LiteRouterKeys.selected(this))||!keyRevision.equals(LiteRouterKeys.revision(this,keySlot)))){
                        selection.change(route,getPreferences(0).getString(route.modelPref(),""));renderModels.accept("");
                        catalogHint.setText(lr("Ключ изменился. Обновите список моделей.","Key changed. Refresh the model list."));return;
                    }
                    if(!ok){catalogHint.setText(lr("Каталог недоступен. Повторите обновление.","Catalog unavailable. Refresh again."));return;}
                    String previous=selection.modelAt(hiveModel.getSelectedItemPosition());
                    if(selection.apply(route,request,ids,free)){
                        renderModels.accept(previous);
                        catalogHint.setText(selection.ids().size()<=1?lr("Нет доступных моделей","No available models"):
                            lr("Модели из каталога выбранного провайдера","Models from the selected provider catalog"));
                    }
                });
            },"eva-hive-catalog").start();
        };
        reloadModels.setOnClickListener(v->refreshModels.run());
        hiveProvider.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener(){
            @Override public void onItemSelected(AdapterView<?> parent,View item,int pos,long id){
                if(pos<0||pos>=routes.size()||parent.getSelectedItemPosition()!=pos)return;
                RouterProvider route=routes.get(pos);
                if(route==selection.provider())return;
                String preferred=getPreferences(0).getString(route.modelPref(),"");
                selection.change(route,preferred);renderModels.accept(preferred);reloadModels.setEnabled(true);refreshModels.run();
            }
            @Override public void onNothingSelected(AdapterView<?> parent){}
        });
        EditText task=new EditText(this);task.setHint(lr("Что проверять регулярно?","What should I check regularly?"));task.setGravity(android.view.Gravity.TOP|android.view.Gravity.START);
        task.setInputType(android.text.InputType.TYPE_CLASS_TEXT|android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE);task.setMinLines(3);task.setMaxLines(6);form.addView(task);
        Spinner interval=evaSpinner();interval.setAdapter(pickerAdapter(java.util.Arrays.asList(lr("Каждые 15 минут","Every 15 minutes"),lr("Каждый час","Every hour"),lr("Каждые 6 часов","Every 6 hours"),lr("Каждые 24 часа","Every 24 hours"))));form.addView(interval);
        Spinner chatMode=hiveChatModeSelector(form,HiveTaskHistory.NEW_PER_RUN);
        CheckBox network=new CheckBox(this);network.setText(lr("Разрешить публичный поиск","Allow public search"));form.addView(network);
        CheckBox github=new CheckBox(this);github.setText(lr("Читать привязанный репозиторий GitHub","Read linked GitHub repository"));
        boolean canGithub=!githubSession.isEmpty()&&!project.repository.isEmpty()&&!project.branch.isEmpty()
            &&getPreferences(0).getBoolean("use_github_account",false);
        github.setEnabled(canGithub);form.addView(github);
        CheckBox publish=new CheckBox(this);publish.setText(lr("Разрешить автоматическую публикацию в эту ветку","Allow automatic publishing to this branch"));
        publish.setEnabled(false);form.addView(publish);
        github.setOnCheckedChangeListener((v,checked)->{
            if(checked)network.setChecked(false);
            network.setEnabled(!checked);publish.setEnabled(checked);
            if(!checked)publish.setChecked(false);
        });
        form.addView(label(lr("Ева запускает модель в фоне и может делегировать работу специалистам. Запросы могут оплачиваться провайдеру. Публикация требует отдельного разрешения. Android может задерживать запуск.","Eva runs the model in the background and can delegate to specialists. Provider requests may incur charges. Publishing requires separate permission. Android may delay the start."),12,MUTED));
        for(int i=1;i<form.getChildCount();i++){
            View child=form.getChildAt(i);
            LinearLayout.LayoutParams lp=(LinearLayout.LayoutParams)child.getLayoutParams();
            lp.topMargin=dp(8);child.setLayoutParams(lp);
        }
        final String session=githubSession;
        EvaDialog dialog=new EvaDialogBuilder().setTitle(lr("Новая задача Улья","New Hive task"))
            .setView(form).setNegativeButton(lr("Отмена","Cancel"),null).setPositiveButton(lr("Создать и запустить","Create and start"),null).create();
        dialog.setOnDismissListener(d->selection.close());
        dialog.show();refreshModels.run();
        dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).setOnClickListener(v->{
            int providerPosition=hiveProvider.getSelectedItemPosition();
            final RouterProvider provider=selection.provider();
            final String model=selection.modelAt(hiveModel.getSelectedItemPosition());
            if(providerPosition<0||providerPosition>=routes.size()||routes.get(providerPosition)!=provider||
                !ProviderSecret.isSaved(this,provider)||model.isEmpty()){
                catalogHint.setText(lr("Выберите подключённого провайдера и модель","Select a connected provider and model"));return;
            }
            String text=task.getText().toString().trim();
            if(text.isEmpty()||text.getBytes(StandardCharsets.UTF_8).length>8000){task.setError(lr("От 1 до 8000 байт","1 to 8000 bytes"));return;}
            long[] intervals={900000L,3600000L,21600000L,86400000L};
            try{
                JSONObject def=new JSONObject().put("project",project.id).put("provider",provider.id).put("model",model)
                    .put("task",text).put("network",network.isChecked()).put("publish",publish.isChecked())
                    .put("github_session",github.isChecked()?session:"")
                    .put("repository",github.isChecked()?project.repository:"").put("branch",github.isChecked()?project.branch:"")
                    .put("interval_ms",intervals[interval.getSelectedItemPosition()])
                    .put("chat_mode",HiveTaskHistory.selectedChatMode(chatMode.getSelectedItemPosition()));
                Runnable save=()->{
                    dialog.dismiss();hiveRequest("create",def,result->{
                        boolean scheduled=result.optBoolean("wakeups_scheduled",false);
                        if(currentPage==MobileNavigation.TASKS)refreshTasks();
                        Toast.makeText(this,scheduled?"Задача создана":"Задача сохранена, Android не разрешил запуск",Toast.LENGTH_LONG).show();
                    });
                };
                if(publish.isChecked()){
                    new EvaDialogBuilder().setTitle(lr("Разрешить публикацию?","Allow publishing?")).setDangerousPositive()
                        .setMessage(lr("Ева сможет без повторного запроса изменять ","Eva may modify ")+project.repository+" · "+project.branch+
                            lr(" при каждом запуске. Изменения будут отправлены в GitHub. Остановить доступ можно в расписании."," on each run without asking again. Changes will be sent to GitHub. You can revoke access in the schedule."))
                        .setNegativeButton(lr("Отмена","Cancel"),null).setPositiveButton(lr("Разрешить","Allow"), (d,w)->save.run()).show();
                }else save.run();
            }catch(JSONException|RuntimeException e){task.setError(lr("Не удалось создать задачу","Could not create task"));}
        });
    }
    private void hiveRequest(String action,JSONObject payload,java.util.function.Consumer<JSONObject> done){
        hiveRequest(action,payload,done,()->{});
    }
    private void hiveRequest(String action,JSONObject payload,java.util.function.Consumer<JSONObject> done,Runnable failed){
        hiveRequest(action,payload,done,failed,true);
    }
    private void hiveRequest(String action,JSONObject payload,java.util.function.Consumer<JSONObject> done,Runnable failed,boolean showErrorToast){
        new Thread(()->{
            try{
                JSONObject result=HiveJobService.request(this,action,payload);
                runOnUiThread(()->{if(!isDestroyed()&&!isFinishing())done.accept(result);});
            }catch(Exception|LinkageError e){
                runOnUiThread(()->{if(!isDestroyed()&&!isFinishing()){failed.run();if(showErrorToast)Toast.makeText(this,lr("Улей недоступен. Повторите попытку.","Hive unavailable. Try again."),Toast.LENGTH_LONG).show();}});
            }
        },"eva-hive-management").start();
    }
    private String hiveTime(long millis){
        return millis>0?java.text.DateFormat.getDateTimeInstance().format(new java.util.Date(millis)):"—";
    }
    private void addScreenHeading(LinearLayout parent,String eyebrow,String title){
        LinearLayout banner=vertical();
        boolean portrait=title.equals("Агенты")||title.equals("Задачи")||title.equals("Tasks");
        if(portrait){
            banner.setBackground(scene(title.equals("Агенты")?R.drawable.eva_window:R.drawable.eva_tablet,true,0x36457395));
            banner.setMinimumHeight(dp(118));
        }
        banner.setPadding(dp(10),dp(12),dp(10),dp(10));
        TextView name=heading(title,26);
        name.setAccessibilityHeading(true);
        if(title.equals("Настройки")){
            NavIcon gear=new NavIcon(4);
            gear.setBounds(0,0,dp(36),dp(36));
            name.setCompoundDrawables(null,null,gear,null);
            name.setSelected(true);
        }
        banner.addView(name);
        TextView overline=label(eyebrow,13,0xffbcd2e7);
        banner.addView(overline);
        parent.addView(banner);
    }
    private void addGroupHeading(LinearLayout parent,String value){
        TextView title=heading(value,17);title.setAccessibilityHeading(true);title.setPadding(dp(2),dp(12),0,dp(3));parent.addView(title);
    }
    private GradientDrawable rounded(int fill,int stroke,int radius){GradientDrawable d=new GradientDrawable();d.setColor(fill);d.setCornerRadius(dp(radius));d.setStroke(dp(1),stroke);return d;}
    private TextView heading(String value,int size){TextView t=label(value,size,TEXT);t.setTypeface(android.graphics.Typeface.create("sans-serif-medium",android.graphics.Typeface.NORMAL));return t;}
    private LinearLayout section(LinearLayout parent,String name,int icon){
        LinearLayout card=vertical();card.setPadding(dp(12),dp(8),dp(12),dp(8));card.setBackground(glass());
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(8);parent.addView(card,lp);
        TextView title=heading(name,16);title.setGravity(android.view.Gravity.CENTER_VERTICAL);title.setCompoundDrawablesRelativeWithIntrinsicBounds(new NavIcon(icon),null,null,null);title.setCompoundDrawablePadding(dp(10));card.addView(title);return card;
    }
    private void setSectionChevron(TextView title,boolean open){
        android.graphics.drawable.Drawable[] existing=title.getCompoundDrawablesRelative();
        title.setCompoundDrawablesRelative(existing[0],existing[1],new MenuChevron(open),existing[3]);
    }
    // Collapse only the presentation, retaining the existing controls, listeners and consent state.
    private void foldSection(LinearLayout card,boolean initiallyOpen){
        foldSection(card,initiallyOpen,()->"",refresh->{});
    }
    private LinearLayout foldSection(LinearLayout card,boolean initiallyOpen,java.util.function.Supplier<String> summary,java.util.function.Consumer<Runnable> registration){
        TextView title=(TextView)card.getChildAt(0);
        String name=title.getText().toString();
        LinearLayout body=vertical();
        while(card.getChildCount()>1){View child=card.getChildAt(1);card.removeViewAt(1);body.addView(child);}
        card.addView(body,new LinearLayout.LayoutParams(-1,-2));
        card.setPadding(dp(12),dp(5),dp(12),dp(5));
        title.setPadding(0,dp(5),0,dp(5));
        body.setPadding(0,dp(4),0,dp(8));
        title.setMinHeight(dp(TOUCH_SIZE));title.setFocusable(true);
        Runnable update=()->{
            boolean open=body.getVisibility()==View.VISIBLE;
            String detail=open?"":summary.get();
            String heading=name;
            setSectionChevron(title,open);
            android.text.SpannableString text=new android.text.SpannableString(detail.isEmpty()?heading:heading+"\n"+detail);
            if(!detail.isEmpty()){
                int start=heading.length()+1;
                text.setSpan(new android.text.style.RelativeSizeSpan(.78f),start,text.length(),android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                text.setSpan(new android.text.style.ForegroundColorSpan(MUTED),start,text.length(),android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            }
            title.setText(text);title.setContentDescription(name+(detail.isEmpty()?"":", "+detail)+(open?", свернуть":", раскрыть"));
        };
        body.setVisibility(initiallyOpen?View.VISIBLE:View.GONE);update.run();
        title.setOnClickListener(v->{body.setVisibility(body.getVisibility()==View.VISIBLE?View.GONE:View.VISIBLE);update.run();});
        registration.accept(update);return body;
    }
    // One visual surface for every app-owned confirmation and form. Android still
    // owns the window lifecycle, back handling, accessibility and IME resizing.
    private GradientDrawable dialogSurface(){
        return rounded(SURFACE,BORDER,18);
    }
    private void styleDialogContent(View view){
        if(view instanceof EditText){styleField(view);return;}
        if(view instanceof Spinner){styleSpinner((Spinner)view);return;}
        if(view instanceof CheckBox||view instanceof RadioButton){
            android.widget.CompoundButton check=(android.widget.CompoundButton)view;
            check.setTextColor(new android.content.res.ColorStateList(
                new int[][]{new int[]{-android.R.attr.state_enabled},new int[]{}},new int[]{0xff9290a3,TEXT}));
            check.setTextSize(14);check.setMinHeight(dp(TOUCH_SIZE));check.setPadding(dp(6),dp(6),dp(6),dp(6));
            check.setButtonTintList(new android.content.res.ColorStateList(
                new int[][]{new int[]{-android.R.attr.state_enabled},new int[]{android.R.attr.state_checked},new int[]{}},
                new int[]{0xff686475,ACCENT,MUTED}));return;
        }
        // Buttons and labels supplied by existing screens already have semantic styles.
        if(view instanceof android.view.ViewGroup&&!(view instanceof AdapterView)){
            android.view.ViewGroup group=(android.view.ViewGroup)view;
            for(int i=0;i<group.getChildCount();i++)styleDialogContent(group.getChildAt(i));
        }
    }
    private android.graphics.drawable.Drawable stopSurface(boolean enabled){
        android.graphics.drawable.LayerDrawable result=new android.graphics.drawable.LayerDrawable(
            new android.graphics.drawable.Drawable[]{rounded(enabled?0xff443244:0xff2e293b,enabled?0xffb67d91:BORDER_SOFT,CONTROL_RADIUS),
                rounded(enabled?0xfff4eaf3:0xff92899e,0x00000000,3)});
        result.setLayerGravity(1,Gravity.CENTER);result.setLayerSize(1,dp(18),dp(18));
        return result;
    }
    private void styleStopButton(Button button){
        android.graphics.drawable.StateListDrawable states=new android.graphics.drawable.StateListDrawable();
        states.addState(new int[]{-android.R.attr.state_enabled},stopSurface(false));
        states.addState(new int[]{},stopSurface(true));
        button.setBackgroundTintList(null);
        button.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x33ffffff),states,null));
    }
    private void styleDangerButton(Button button){
        styleChatButton(button);
        android.graphics.drawable.StateListDrawable states=new android.graphics.drawable.StateListDrawable();
        states.addState(new int[]{-android.R.attr.state_enabled},rounded(0xff222a3a,0x5030394c,CONTROL_RADIUS));
        states.addState(new int[]{},gradient(new int[]{0xff803f50,0xff58304b},0xffbc7184,CONTROL_RADIUS));
        button.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x33ffffff),states,null));
    }
    private final class EvaDialogBuilder {
        private String title="",message="";
        private View content;
        private String[] items;
        private android.content.DialogInterface.OnClickListener itemListener;
        private final java.util.LinkedHashMap<Integer,String> labels=new java.util.LinkedHashMap<>();
        private final java.util.HashMap<Integer,android.content.DialogInterface.OnClickListener> listeners=new java.util.HashMap<>();
        private boolean cancelable=true,pickerBody,dangerousPositive;
        EvaDialogBuilder setTitle(String value){title=value;return this;}
        EvaDialogBuilder setMessage(String value){message=value;return this;}
        EvaDialogBuilder setView(View value){content=value;return this;}
        EvaDialogBuilder setItems(String[] value,android.content.DialogInterface.OnClickListener listener){items=value;itemListener=listener;return this;}
        EvaDialogBuilder setCancelable(boolean value){cancelable=value;return this;}
        EvaDialogBuilder setPickerBody(){pickerBody=true;return this;}
        EvaDialogBuilder setDangerousPositive(){dangerousPositive=true;return this;}
        private EvaDialogBuilder button(int which,String text,android.content.DialogInterface.OnClickListener listener){
            labels.put(which,text);listeners.put(which,listener);return this;
        }
        EvaDialogBuilder setPositiveButton(String text,android.content.DialogInterface.OnClickListener listener){return button(android.content.DialogInterface.BUTTON_POSITIVE,text,listener);}
        EvaDialogBuilder setNegativeButton(String text,android.content.DialogInterface.OnClickListener listener){return button(android.content.DialogInterface.BUTTON_NEGATIVE,text,listener);}
        EvaDialogBuilder setNeutralButton(String text,android.content.DialogInterface.OnClickListener listener){return button(android.content.DialogInterface.BUTTON_NEUTRAL,text,listener);}
        EvaDialog create(){return new EvaDialog(this);}
        EvaDialog show(){EvaDialog dialog=create();dialog.show();return dialog;}
    }
    private final class EvaDialog extends android.app.Dialog {
        private final java.util.HashMap<Integer,Button> buttons=new java.util.HashMap<>();
        private final boolean pickerBody;
        EvaDialog(EvaDialogBuilder spec){
            super(MainActivity.this);
            pickerBody=spec.pickerBody;
            requestWindowFeature(android.view.Window.FEATURE_NO_TITLE);
            setCancelable(spec.cancelable);setCanceledOnTouchOutside(false);
            LinearLayout root=vertical();root.setPadding(dp(20),dp(18),dp(20),dp(16));
            root.setBackground(dialogSurface());root.setFocusableInTouchMode(true);
            root.setDescendantFocusability(android.view.ViewGroup.FOCUS_BEFORE_DESCENDANTS);
            TextView title=heading(spec.title,21);title.setAccessibilityHeading(true);
            root.addView(title,new LinearLayout.LayoutParams(-1,-2));
            LinearLayout body=vertical();body.setPadding(0,dp(14),0,dp(14));
            if(!spec.message.isEmpty()){
                TextView text=label(spec.message,15,0xffd5e0f5);text.setLineSpacing(dp(2),1.08f);
                body.addView(text,new LinearLayout.LayoutParams(-1,-2));
            }
            if(spec.content!=null){
                styleDialogContent(spec.content);
                // The dialog owns outer spacing; form content should not double it.
                if(spec.content instanceof LinearLayout)spec.content.setPadding(0,0,0,0);
                body.addView(spec.content,new LinearLayout.LayoutParams(-1,pickerBody?0:-2,pickerBody?1:0));
            }
            if(spec.items!=null){
                for(int i=0;i<spec.items.length;i++){
                    final int index=i;
                    Button choice=action(spec.items[i]);choice.setGravity(android.view.Gravity.START|android.view.Gravity.CENTER_VERTICAL);
                    LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(6);body.addView(choice,lp);
                    choice.setOnClickListener(v->{dismiss();if(spec.itemListener!=null)spec.itemListener.onClick(this,index);});
                }
            }
            if(pickerBody)root.addView(body,new LinearLayout.LayoutParams(-1,0,1));
            else{
                ScrollView scroll=new ScrollView(MainActivity.this);scroll.setFillViewport(false);
                scroll.addView(body,new ScrollView.LayoutParams(-1,-2));
                root.addView(scroll,new LinearLayout.LayoutParams(-1,-2,1));
            }
            LinearLayout actions=new LinearLayout(MainActivity.this);
            actions.setGravity(android.view.Gravity.END|android.view.Gravity.CENTER_VERTICAL);
            int[] order={android.content.DialogInterface.BUTTON_NEGATIVE,android.content.DialogInterface.BUTTON_NEUTRAL,android.content.DialogInterface.BUTTON_POSITIVE};
            for(int which:order){
                String text=spec.labels.get(which);if(text==null)continue;
                Button button=action(text);button.setMinWidth(0);button.setMinimumWidth(0);button.setPadding(dp(8),dp(8),dp(8),dp(8));
                if(which==android.content.DialogInterface.BUTTON_POSITIVE){
                    if(spec.dangerousPositive)styleDangerButton(button);else stylePrimaryButton(button);
                }
                LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(0,-2,1);
                if(actions.getChildCount()>0)lp.leftMargin=dp(8);
                actions.addView(button,lp);buttons.put(which,button);
                button.setOnClickListener(v->{
                    android.content.DialogInterface.OnClickListener listener=spec.listeners.get(which);
                    dismiss();if(listener!=null)listener.onClick(this,which);
                });
            }
            if(actions.getChildCount()>0)root.addView(actions,new LinearLayout.LayoutParams(-1,-2));
            setContentView(root);root.requestFocus();
            android.view.Window window=getWindow();
            if(window!=null){
                window.setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT));
                window.addFlags(android.view.WindowManager.LayoutParams.FLAG_DIM_BEHIND);window.setDimAmount(.62f);
                window.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN|android.view.WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
            }
        }
        Button getButton(int which){return buttons.get(which);}
        @Override public void show(){
            super.show();
            android.view.Window window=getWindow();if(window==null)return;
            android.content.res.Configuration config=getResources().getConfiguration();
            int width=dp(EvaSurfaceSize.dialogWidth(config.screenWidthDp));
            int height=pickerBody?dp(EvaSurfaceSize.pickerHeight(config.screenHeightDp)):-2;
            window.setGravity(android.view.Gravity.CENTER);
            window.setLayout(width,height);
        }
    }
    // Native Menu is only a data model; the actual popup is an Eva surface.
    private final class EvaPopupMenu {
        private final View anchor;
        private final android.widget.PopupMenu model;
        private android.widget.PopupMenu.OnMenuItemClickListener listener;
        EvaPopupMenu(View anchor){this.anchor=anchor;model=new android.widget.PopupMenu(MainActivity.this,anchor);}
        android.view.Menu getMenu(){return model.getMenu();}
        void setOnMenuItemClickListener(android.widget.PopupMenu.OnMenuItemClickListener value){listener=value;}
        void show(){
            if(!anchor.isAttachedToWindow())return;
            LinearLayout content=vertical();content.setPadding(dp(8),dp(8),dp(8),dp(8));content.setBackground(dialogSurface());
            int width=dp(EvaSurfaceSize.menuWidth(getResources().getConfiguration().screenWidthDp));
            PopupWindow popup=new PopupWindow(content,width,-2,true);
            popup.setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT));
            popup.setOutsideTouchable(true);popup.setElevation(dp(8));popup.setClippingEnabled(true);
            android.view.Menu menu=getMenu();
            for(int i=0;i<menu.size();i++){
                android.view.MenuItem item=menu.getItem(i);if(!item.isVisible())continue;
                Button button=action(item.getTitle().toString());button.setGravity(android.view.Gravity.START|android.view.Gravity.CENTER_VERTICAL);
                if(item.getTitle().toString().equals("Удалить")){button.setTextColor(0xffffb1bc);}
                button.setEnabled(item.isEnabled());
                LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);if(content.getChildCount()>0)lp.topMargin=dp(4);
                content.addView(button,lp);
                button.setOnClickListener(v->{if(!item.isEnabled())return;popup.dismiss();if(listener!=null)listener.onMenuItemClick(item);});
            }
            if(content.getChildCount()>0)popup.showAsDropDown(anchor,0,dp(4),android.view.Gravity.END);
        }
    }
    private void styleField(View field){
        field.setBackground(rounded(INPUT,BORDER,CONTROL_RADIUS));field.setPadding(dp(12),dp(SPACE),dp(12),dp(SPACE));field.setMinimumHeight(dp(TOUCH_SIZE));
        if(field instanceof EditText){EditText input=(EditText)field;input.setTextSize(15);input.setTextColor(TEXT);input.setHintTextColor(MUTED);input.setHighlightColor(ACCENT_SOFT);}
    }
    private void styleSection(LinearLayout card){
        for(int i=0;i<card.getChildCount();i++){View child=card.getChildAt(i);LinearLayout.LayoutParams lp=(LinearLayout.LayoutParams)child.getLayoutParams();if(i>0)lp.topMargin=dp(5);child.setLayoutParams(lp);
            if(child instanceof android.widget.Switch)styleToggle((android.widget.Switch)child);else if(child instanceof Button)styleChatButton((Button)child);else if(child instanceof EditText)styleField(child);else if(child instanceof Spinner)styleSpinner((Spinner)child);
        }
    }
    private void styleToggle(android.widget.Switch toggle){
        toggle.setMinHeight(dp(TOUCH_SIZE));toggle.setMinimumHeight(dp(TOUCH_SIZE));toggle.setPadding(dp(10),dp(6),dp(10),dp(6));toggle.setTextSize(14);toggle.setShowText(false);
        toggle.setBackgroundTintList(null);toggle.setBackground(rounded(0x60233247,0x204b5c7d,ROW_RADIUS));
        int[][] states={{android.R.attr.state_checked},{}};
        toggle.setThumbTintList(new android.content.res.ColorStateList(states,new int[]{ACCENT,0xff8796ac}));
        toggle.setTrackTintList(new android.content.res.ColorStateList(states,new int[]{0xff41677a,0xff303d50}));
    }
    private void styleChatButton(Button button){styleButton(button,false);}
    private void stylePrimaryButton(Button button){styleButton(button,true);}
    private void styleButton(Button button,boolean primary){
        button.setAllCaps(false);button.setTextSize(14);button.setMinHeight(dp(TOUCH_SIZE));button.setMinimumHeight(dp(TOUCH_SIZE));button.setPadding(dp(12),dp(SPACE),dp(12),dp(SPACE));
        android.graphics.drawable.StateListDrawable states=new android.graphics.drawable.StateListDrawable();
        states.addState(new int[]{-android.R.attr.state_enabled},rounded(0xff222a3a,0x5030394c,CONTROL_RADIUS));
        states.addState(new int[]{},primary?accent():rounded(SURFACE,BORDER_SOFT,CONTROL_RADIUS));
        button.setBackgroundTintList(null);button.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(0x33ffffff),states,null));
        button.setTextColor(new android.content.res.ColorStateList(new int[][]{new int[]{-android.R.attr.state_enabled},new int[]{}},new int[]{0xff929db2,TEXT}));
    }
    private TextView addBubble(LinearLayout parent,String body,boolean user){return addBubbleAt(parent,body,user,parent.getChildCount());}
    private TextView addBubbleAt(LinearLayout parent,String body,boolean user,int index){
        TextView bubble=label(body,16,TEXT);
        if(!user){try{bubble.setText(ChatMarkdownSpans.format(body));}catch(RuntimeException ignored){bubble.setText(body);}}
        bubble.setTextIsSelectable(true);
        installMessageLongPress(bubble,parent,body,user);
        bubble.setCustomSelectionActionModeCallback(new android.view.ActionMode.Callback(){
            private void addCopy(android.view.Menu menu){
                if(menu.findItem(COPY_MESSAGE_ACTION)==null)menu.add(0,COPY_MESSAGE_ACTION,0,"Копировать сообщение")
                    .setShowAsAction(android.view.MenuItem.SHOW_AS_ACTION_IF_ROOM);
                if(user&&cancellableBubble(bubble)!=null){
                    if(menu.findItem(CANCEL_WAITING_ACTION)==null)menu.add(0,CANCEL_WAITING_ACTION,1,"Отменить отправку");
                }else menu.removeItem(CANCEL_WAITING_ACTION);
                if(!user&&ui.messageJournals.containsKey(bubble)){
                    if(menu.findItem(JOURNAL_ACTION)==null)menu.add(0,JOURNAL_ACTION,2,companionText("Ход выполнения","Task activity"));
                }else menu.removeItem(JOURNAL_ACTION);
            }
            @Override public boolean onCreateActionMode(android.view.ActionMode mode,android.view.Menu menu){addCopy(menu);return true;}
            @Override public boolean onPrepareActionMode(android.view.ActionMode mode,android.view.Menu menu){addCopy(menu);return true;}
            @Override public boolean onActionItemClicked(android.view.ActionMode mode,android.view.MenuItem item){
                if(item.getItemId()==CANCEL_WAITING_ACTION){
                    ChatSendQueue.Item waiting=cancellableBubble(bubble);mode.finish();
                    if(waiting!=null)confirmCancelWaiting(waiting);return true;
                }
                if(item.getItemId()==JOURNAL_ACTION){mode.finish();showActivityJournal(ui.messageJournals.get(bubble));return true;}
                if(item.getItemId()!=COPY_MESSAGE_ACTION)return false;
                copyChatMessage(body);mode.finish();return true;
            }
            @Override public void onDestroyActionMode(android.view.ActionMode mode){}
        });
        bubble.setLineSpacing(dp(2),1.10f);bubble.setPadding(dp(user?14:6),dp(user?11:8),dp(user?14:6),dp(user?11:8));
        if(user)bubble.setBackground(gradient(new int[]{0x388d82e8,0x1a8d82e8},BORDER,CONTROL_RADIUS));
        else {bubble.setBackground(null);bubble.setPadding(dp(6),dp(6),dp(6),dp(6));}
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(user?-2:-1,-2);lp.gravity=user?android.view.Gravity.END:android.view.Gravity.START;
        lp.topMargin=dp(user?12:8);lp.setMarginStart(user?dp(30):0);lp.setMarginEnd(user?0:dp(2));parent.addView(bubble,index,lp);return bubble;
    }
    private void addPersonalProjectDraftAction(ChatRuntime run,TextView bubble,String text){
        if(!ChatCatalog.isPersonalChat(run.id)||bubble.getParent()!=run.messages)return;
        Button prepare=action(companionText("Подготовить задачу в проекте","Prepare project task"));
        prepare.setTextSize(12);LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-2,-2);lp.gravity=Gravity.START;
        run.messages.addView(prepare,run.messages.indexOfChild(bubble)+1,lp);
        prepare.setOnClickListener(v->{if(isCurrentMessage(run.messages,bubble))showPersonalProjectDraft(run,bubble,text);});
    }
    private void showPersonalProjectDraft(ChatRuntime source,TextView bubble,String text){
        if(!ChatCatalog.isPersonalChat(source.id)||!isCurrentMessage(source.messages,bubble)||githubAccountBusy)return;
        ArrayList<ChatCatalog.Item> options=new ArrayList<>(catalog.projects());
        if(options.isEmpty())return;
        ArrayList<String> labels=new ArrayList<>();
        for(ChatCatalog.Item project:options)labels.add(project.name+(project.repository.isEmpty()?" · "+companionText("без GitHub","without GitHub"):" · "+project.repository+" / "+project.branch));
        LinearLayout form=vertical();form.setPadding(dp(20),dp(8),dp(20),dp(8));
        form.addView(label(companionText("Проект","Project"),13,MUTED));
        Spinner target=evaSpinner();target.setAdapter(pickerAdapter(labels));
        ChatCatalog.Item active=catalog.activeProject();
        if(active!=null)for(int i=0;i<options.size();i++)if(options.get(i).id.equals(active.id)){target.setSelection(i);break;}
        form.addView(target);
        form.addView(label(companionText("Краткая задача","Short objective"),13,MUTED));
        EditText objective=new EditText(this);objective.setMinLines(2);objective.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(512)});
        objective.setHint(companionText("Сформулируйте цель до 512 байт","Write an objective up to 512 bytes"));
        String suggested=PersonalProjectDraft.objective(text);
        objective.setText(suggested);styleField(objective);form.addView(objective);
        if(suggested.isEmpty())form.addView(label(companionText("Ответ слишком длинный для автоматического заполнения. Введите короткую цель.","The answer is too long to prefill. Enter a short objective."),12,MUTED));
        form.addView(label(companionText("Создастся новый чат с черновиком. Отправьте задачу сами. История личной беседы, вложения и разрешения не перенесутся.","A new chat will contain a draft. Send the task yourself. Personal history, attachments and grants are not transferred."),12,MUTED));
        EvaDialog dialog=new EvaDialogBuilder().setTitle(companionText("Подготовить задачу","Prepare task")).setView(form)
            .setNegativeButton(companionText("Отмена","Cancel"),null).setPositiveButton(companionText("Открыть черновик","Open draft"),null).create();
        dialog.setOnShowListener(d->dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).setOnClickListener(v->{
            if(!isCurrentMessage(source.messages,bubble)||githubAccountBusy){dialog.dismiss();return;}
            String goal=PersonalProjectDraft.objective(objective.getText().toString());
            if(goal.isEmpty()){objective.setError(companionText("Введите цель до 512 байт","Enter an objective up to 512 bytes"));return;}
            int position=target.getSelectedItemPosition();if(position<0||position>=options.size())return;
            ChatCatalog.Item chosen=options.get(position);
            if(!PersonalProjectDraft.sameTarget(chosen,catalog.project(chosen.id))){
                Toast.makeText(this,companionText("Проект изменился. Откройте выбор заново.","The project changed. Reopen the picker."),Toast.LENGTH_LONG).show();dialog.dismiss();return;
            }
            // No dispatch, model call, publication or implicit permission.
            v.setEnabled(false);rememberDraft();catalog.addChat(chosen.id);
            String child=catalog.chatId();
            if(ChatCatalog.isPersonalChat(child)||!chosen.id.equals(catalog.projectForChat(child))){dialog.dismiss();return;}
            chatDrafts.put(child,goal);restoreDraft();showSelectedChat();dialog.dismiss();
        }));dialog.show();
    }
    private boolean isCurrentMessage(LinearLayout parent,TextView bubble){
        return ui!=null&&ui.messages==parent&&ui.id.equals(catalog.chatId())&&bubble.getParent()==parent&&bubble.isAttachedToWindow();
    }
    private void installMessageLongPress(TextView bubble,LinearLayout parent,String body,boolean user){
        bubble.setOnLongClickListener(v->{
            if(!isCurrentMessage(parent,bubble))return true;
            EvaPopupMenu menu=new EvaPopupMenu(bubble);
            menu.getMenu().add(0,1,0,companionText("Копировать","Copy"));
            menu.getMenu().add(0,2,1,companionText("Выделить текст","Select text"));
            if(!catalog.scheduledChat(ui.id))menu.getMenu().add(0,3,2,companionText("Ответить","Reply"));
            menu.setOnMenuItemClickListener(item->{
                if(!isCurrentMessage(parent,bubble))return false;
                switch(item.getItemId()){
                    case 1:copyChatMessage(body);return true;
                    case 2:selectMessageText(bubble,parent,body,user);return true;
                    case 3:
                        if(catalog.scheduledChat(ui.id))return false;
                        String draft=ChatMessageReply.draft(user,body);
                        if(draft.isEmpty())return false;
                        replyDrafts.put(ui.id,draft);refreshReplyBanner();focusQueueDraft();return true;
                    default:return false;
                }
            });menu.show();return true;
        });
    }
    private void selectMessageText(TextView bubble,LinearLayout parent,String body,boolean user){
        // Bypass our popup for one native selectable TextView long press.
        bubble.setOnLongClickListener(null);bubble.requestFocus();
        boolean selected=bubble.performLongClick();
        installMessageLongPress(bubble,parent,body,user);
        if(!selected){
            TextView value=label(bubble.getText().toString(),16,TEXT);
            value.setTextIsSelectable(true);value.setPadding(dp(8),dp(4),dp(8),dp(4));
            new EvaDialogBuilder().setTitle(companionText("Выделить текст","Select text"))
                .setView(value).setNegativeButton(companionText("Закрыть","Close"),null).show();
        }
    }
    private void refreshReplyBanner(){
        if(replyBanner==null||replyDrafts==null||catalog==null)return;
        String draft=replyDrafts.get(catalog.chatId());
        String preview=ChatMessageReply.preview(draft);
        replyBanner.setVisibility(preview.isEmpty()?View.GONE:View.VISIBLE);
        if(!preview.isEmpty())replyBannerText.setText("↪ "+ChatMessageReply.authorLabel(draft,"en".equals(java.util.Locale.getDefault().getLanguage()))+": "+preview);
    }
    private void openTab(int index){
        selectPage(index);
        if(MobileNavigation.isPrimary(index)){
            closeHomeSearch();
            showHome();
            homeScroll.scrollTo(0,0);
        }
    }
    private void selectPage(int index){boolean returningToChat=currentPage!=0&&index==0;if(currentPage==0&&index!=0&&chatPane.getVisibility()==View.VISIBLE){closeActivityJournal();rememberDraft();deactivateChatInput();}currentPage=MobileNavigation.restorePage(index);for(int i=0;i<screens.size();i++){screens.get(i).setVisibility(i==currentPage?View.VISIBLE:View.GONE);if(tabs.get(i)==null)continue;tabs.get(i).setTextColor(i==currentPage?TEXT:MUTED);tabs.get(i).setSelected(i==currentPage);tabs.get(i).setBackground(primaryNavigation(i==currentPage));}if(returningToChat)deactivateChatInput();refreshEvaNavigation();updateChatChrome();if(currentPage==4&&memoryRefresh!=null)refreshMemory();if(currentPage==4&&deviceRefresh!=null)refreshDeviceHub();if(currentPage==4)refreshProviderAccount();if(currentPage==1||currentPage==2)ensureCore();
        if(currentPage==1)showHiveMapProject();
        if(currentPage==0)refreshScheduledChatCatalog();
        if(currentPage==MobileNavigation.TASKS)refreshTasks();else {coreHandler.removeCallbacks(taskListTick);pendingScheduledChat="";pendingScheduledProject="";pendingScheduledTurn="";closeTaskRunDetail(false);}
    }
    @Override protected void onResume(){
        super.onResume();
        refreshAssistantStatus();
        if(currentPage==0){
            deactivateChatInput();
            if(chatPane.getVisibility()==View.VISIBLE&&AssistantPrompt.CHAT_ID.equals(catalog.chatId())
                    &&!ui.chatBusy&&ui.sendQueue.isEmpty()&&!ui.githubReview&&!AssistantConversation.state().busy())refreshChat();
        }
        coreMonitoring=true;updateForeground=true;ensureCore();
        if(currentPage==0)refreshScheduledChatCatalog();
        if(currentPage==MobileNavigation.TASKS)refreshTasks();
        syncChatLiteRouterQuota();
        if(updatePermissionPending){
            updatePermissionPending=false;
            if(getPackageManager().canRequestPackageInstalls())installVerifiedUpdate();
            else {updateMessage="Установка из Евы не разрешена.";renderUpdate();}
        }
        pollUpdates();
    }
    @Override protected void onPause(){
        rememberDraft();
        if(currentPage==0)deactivateChatInput();
        updateForeground=false;coreHandler.removeCallbacks(taskListTick);coreHandler.removeCallbacks(taskDetailTick);coreHandler.removeCallbacks(chatQuotaTick);updateHandler.removeCallbacks(updateTick);coreMonitoring=false;coreHandler.removeCallbacks(coreCheck);super.onPause();
    }
    private void ensureCore(){
        if(!coreMonitoring||coreChanging||isDestroyed()||isFinishing())return;
        coreChanging=true;
        final String projectCatalog=catalog.hiveProjectsJson();
        final ChatCatalog.Item mapProject=currentPage==1?catalog.activeProject():null;
        final String mapProjectId=mapProject==null?"":mapProject.id;
        new Thread(()->{
            String result;try{result=NativeBridge.probe(getFilesDir().getAbsolutePath());}catch(LinkageError | RuntimeException e){result="Ошибка: "+e.getMessage();}
            String snapshot=null;
            if(CoreReport.state(result)==1){
                try{snapshot=NativeBridge.moduleRequest(getFilesDir().getAbsolutePath(),"syncProjects",mapProjectId,projectCatalog);}
                catch(LinkageError|RuntimeException ignored){}
            }
            DiagnosticLog.record(CoreReport.state(result)==1?DiagnosticLog.Event.CORE_OK:DiagnosticLog.Event.CORE_ERROR,0);
            if(CoreReport.state(result)==1)DiagnosticLog.record(snapshot!=null&&snapshot.startsWith("OK\n")?DiagnosticLog.Event.MODULE_OK:DiagnosticLog.Event.MODULE_ERROR,0);
            final String report=result, moduleSnapshot=snapshot;runOnUiThread(()->{
                coreChanging=false;if(isDestroyed()||isFinishing())return;
                int state=CoreReport.state(report);
                showReport(report==null?"Состояние недоступно":report,moduleSnapshot);
                if(state==1&&currentPage==4&&!memoryLoaded)refreshMemory();
                if(state==1&&currentPage==4&&!deviceLoaded)refreshDeviceHub();
                if(state==1&&currentPage==0)refreshScheduledChatCatalog();
                coreSummary.setText(state==1?"●  Ядро работает":"●  Восстановление ядра…");
                coreSummary.setTextColor(state==1?0xff80dfb4:0xffffc38a);
                storageSummary.setText(CoreReport.storage(report));hiveSummary.setText(CoreReport.hive(report));
                if(coreMonitoring){coreHandler.removeCallbacks(coreCheck);coreHandler.postDelayed(coreCheck,state==1?(currentPage==1||currentPage==2?3000L:30000L):5000L);}
            });
        }).start();
    }
    private void showReport(String report,String snapshot){
        nativeStatus.setText(report);int state=CoreReport.state(report);
        String issue=SettingsPresentation.coreUserIssue(state);
        homeState.setText(issue);homeState.setVisibility(issue.isEmpty()?View.GONE:View.VISIBLE);
        moduleRows.removeAllViews();moduleOverviewRows.removeAllViews();
        moduleCard("Ядро",state==1?"Работает":state==0?"Остановлено":"Нет статуса",state==1);
        moduleCard("SQLite",CoreReport.storage(report),report.contains("Rust / SQLite: OK"));
        moduleCard("Шлюз моделей",state==1&&tlsVerifierReady?"Подключён к чату":"Не готов",state==1&&tlsVerifierReady);
        hiveRows.removeAllViews();agentRows.removeAllViews();
        try{
            if(snapshot==null||!snapshot.startsWith("OK\n"))throw new JSONException("No snapshot");
            JSONObject data=new JSONObject(snapshot.substring(3));
            JSONArray linked=data.optJSONArray("linked_modules");
            if(linked!=null)for(int i=0;i<linked.length();i++){
                JSONObject module=linked.getJSONObject(i);
                boolean ready=module.optBoolean("registered");
                moduleCard(module.getString("id"),ready?"Зарегистрирован · "+module.optInt("capabilities")+" возможностей":"Недоступен",ready);
            }
            if(currentPage==1)renderHiveMap(data.optJSONObject("visual_map"));
            JSONArray cities=data.getJSONArray("cities"),agents=data.getJSONArray("agents");
            int cityCount=data.getInt("city_count"),agentCount=data.getInt("agent_count"),busyCount=data.getInt("busy_count");
            hiveState.setText(data.optBoolean("team_available")?"Команда Core доступна":"Команда Core недоступна");
            LinearLayout overview=new LinearLayout(this);
            addHiveMetric(overview,"Агенты",agentCount);
            addHiveMetric(overview,"В работе",busyCount);
            hiveRows.addView(overview);
            agentsState.setText(agentCount==0?"":"Всего: "+agentCount+" · В работе: "+busyCount);agentsState.setVisibility(agentCount==0?View.GONE:View.VISIBLE);
            moduleCard("Улей",data.optBoolean("team_available")?"Команда доступна через /team":"Команда недоступна",data.optBoolean("team_available"));
            moduleCard("Память",data.optBoolean("memory_ready")?"Хранилище доступно":"Недоступна",data.optBoolean("memory_ready"));
            for(int i=0;i<cities.length();i++){
                JSONObject city=cities.getJSONObject(i);
                String name=city.optString("name");if(name.isEmpty())name=SettingsPresentation.hiveSystemFallback(city.optBoolean("primary"),hiveMapEnglish);
                TextView cityDetails=label(name+" · Секторы: "+city.getInt("sectors")+" · Модули: "+city.getInt("modules")+" · Агенты: "+city.getInt("agents"),12,MUTED);moduleRows.addView(cityDetails);
            }
            if(agents.length()>0){
                int visible=Math.min(6,agents.length());
                String[] names=new String[visible];
                boolean[] busy=new boolean[visible];
                for(int i=0;i<visible;i++){
                    JSONObject member=agents.getJSONObject(i);
                    names[i]=SettingsPresentation.hiveAgentName(member.getString("name"),hiveMapEnglish);
                    busy[i]=member.optBoolean("busy");
                }
                agentRows.addView(new TeamCells(this,names,busy),new LinearLayout.LayoutParams(-1,dp(238)));
            }
            if(agentCount==0){
                LinearLayout empty=vertical();empty.setGravity(Gravity.CENTER_HORIZONTAL);empty.setPadding(dp(16),dp(20),dp(16),dp(18));empty.setBackground(glass());
                ImageView symbol=new ImageView(this);symbol.setImageDrawable(new NavIcon(2));symbol.setBackground(compactGlass());symbol.setPadding(dp(14),dp(14),dp(14),dp(14));symbol.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
                empty.addView(symbol,new LinearLayout.LayoutParams(dp(60),dp(60)));
                TextView emptyTitle=heading("Команда ещё не сформирована",17);emptyTitle.setGravity(Gravity.CENTER);emptyTitle.setPadding(0,dp(12),0,0);empty.addView(emptyTitle);
                TextView hint=label(SettingsPresentation.emptyAgentsHint(data.optBoolean("team_available")),14,MUTED);hint.setGravity(Gravity.CENTER);hint.setPadding(0,dp(12),0,0);empty.addView(hint);
                Button chats=action("Перейти к чатам");stylePrimaryButton(chats);
                chats.setOnClickListener(v->openTab(0));
                LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(16);
                empty.addView(chats,lp);agentRows.addView(empty);
            }
            for(int i=0;i<agents.length();i++){
                JSONObject agent=agents.getJSONObject(i);boolean active=agent.optBoolean("busy");
                LinearLayout card=section(agentRows,SettingsPresentation.hiveAgentName(agent.getString("name"),hiveMapEnglish),2);
                TextView name=(TextView)card.getChildAt(0);
                name.setTextColor(HiveDiagramModel.agentColor(agent.optString("city"),agent.optString("sector"),agent.getString("name")));
                card.addView(label(agent.optString("role")+" · "+agent.optString("city")+" · "+agent.optString("sector"),12,MUTED));
                TextView agentStatus=label(active?"● Занят":"○ Свободен",13,active?0xff80dfb4:MUTED);
                agentStatus.setPadding(dp(8),dp(5),dp(8),dp(5));agentStatus.setBackground(compactGlass());
                card.addView(agentStatus);styleSection(card);
            }
            if(agentCount>agents.length())agentRows.addView(label("Показано "+agents.length()+" из "+agentCount,12,MUTED));
        }catch(JSONException|RuntimeException e){
            hiveRows.removeAllViews();agentRows.removeAllViews();
            if(currentPage==1)renderHiveMap(null);
            hiveState.setText("Мир Улья временно недоступен");agentsState.setText("Не удалось загрузить команду");agentsState.setVisibility(View.VISIBLE);
            moduleCard("Улей","Данные мира недоступны",false);moduleCard("Память","Состояние не подтверждено",false);
        }
    }
    private String hiveMapLabel(String ru,String en){return hiveMapEnglish?en:ru;}

    private void showHiveMapProject(){
        if(hiveMap==null)return;
        ChatCatalog.Item selected=catalog.activeProject();
        String id=selected==null?"":selected.id;
        hiveMapProject.setText(selected==null?hiveMapLabel("Проект не выбран","No project selected"):selected.name);
        if(!id.equals(hiveMapProjectId)||android.os.SystemClock.elapsedRealtime()-hiveMapAt>6000L){
            hiveMapProjectId="";hiveMapAt=0;hiveMap.setModel(null);
            hiveMapCaption.setText(hiveMapLabel("Получение карты выбранного проекта…","Loading selected project map…"));
        }
    }

    private void renderHiveMap(JSONObject visual){
        if(hiveMap==null)return;
        showHiveMapProject();
        ChatCatalog.Item selected=catalog.activeProject();
        if(selected==null||visual==null||visual.optInt("schema_version")!=1||
                !selected.id.equals(visual.optString("project_id"))||
                !("city-logical-"+selected.id).equals(visual.optString("city_id"))){
            hiveMapProjectId="";hiveMapAt=0;hiveMap.setModel(null);
            hiveMapCaption.setText(hiveMapLabel("Карта выбранного проекта пока недоступна","Selected project map is not available yet"));
            return;
        }
        try{
            HiveDiagramModel model=new HiveDiagramModel(selected.id,visual.getString("city_id"),selected.name,
                    visual.getBoolean("has_queen"),visual.getBoolean("queen_working"),visual.getBoolean("paused"),
                    visual.getInt("sector_count"),visual.getInt("module_count"),visual.getInt("agent_count"),
                    visual.getInt("dispatch_count"),visual.getBoolean("truncated"));
            JSONArray sectors=visual.getJSONArray("sectors"),modules=visual.getJSONArray("modules"),
                    edges=visual.getJSONArray("edges"),dispatches=visual.getJSONArray("dispatches");
            for(int i=0;i<Math.min(32,sectors.length());i++){
                JSONObject sector=sectors.getJSONObject(i);
                String id=sector.getString("id");
                model.addSector(id,sector.getString("name"),sector.getString("role"),sector.getInt("q"),sector.getInt("r"));
                JSONArray agents=sector.getJSONArray("agents");
                for(int j=0;j<Math.min(16,agents.length());j++){
                    JSONObject agent=agents.getJSONObject(j);
                    model.addAgent(agent.getString("id"),agent.getString("name"),agent.getString("role"),id,agent.getBoolean("busy"));
                }
            }
            for(int i=0;i<Math.min(96,modules.length());i++){
                JSONObject module=modules.getJSONObject(i);
                model.addModule(module.getString("id"),module.getString("name"),module.optString("district"),
                        module.getInt("hue"),module.getInt("q"),module.getInt("r"),module.getInt("files"));
            }
            for(int i=0;i<Math.min(128,edges.length());i++){
                JSONObject edge=edges.getJSONObject(i);model.addEdge(edge.getString("from"),edge.getString("to"),edge.getBoolean("active"));
            }
            for(int i=0;i<Math.min(64,dispatches.length());i++){
                JSONObject pulse=dispatches.getJSONObject(i);
                model.addDispatch(pulse.getString("from"),pulse.getString("to"),pulse.getString("agent"),pulse.getString("kind"),pulse.optString("access",""));
            }
            hiveMapProjectId=selected.id;
            hiveMapAt=android.os.SystemClock.elapsedRealtime();
            hiveMap.setModel(model);
        }catch(JSONException|RuntimeException invalid){
            hiveMapProjectId="";hiveMapAt=0;hiveMap.setModel(null);
            hiveMapCaption.setText(hiveMapLabel("Карта недоступна: неполные данные","Map unavailable: incomplete data"));
        }
    }

    private void addHiveMetric(LinearLayout parent,String name,int value){
        LinearLayout tile=vertical();tile.setGravity(Gravity.CENTER_HORIZONTAL);tile.setPadding(dp(4),dp(10),dp(4),dp(10));tile.setBackground(compactGlass());
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(0,-2,1f);lp.leftMargin=dp(2);lp.rightMargin=dp(2);parent.addView(tile,lp);
        TextView count=heading(Integer.toString(value),26);count.setTextColor(ACCENT);count.setGravity(Gravity.CENTER);tile.addView(count);
        TextView caption=label(name,12,0xffb0bfd8);caption.setGravity(Gravity.CENTER);tile.addView(caption);
    }
    private void moduleCard(String title,String value,boolean ready){
        TextView row=label(title+" · "+value,13,ready?0xff80dfb4:MUTED);row.setPadding(0,dp(5),0,dp(5));moduleRows.addView(row);
        LinearLayout tile=vertical();tile.setPadding(dp(12),dp(12),dp(12),dp(12));tile.setBackground(glass());
        android.content.res.Configuration config=getResources().getConfiguration();
        boolean twoColumns=SettingsPresentation.moduleColumns(config.screenWidthDp,config.fontScale)==2;
        LinearLayout last=moduleOverviewRows.getChildCount()==0?null:(LinearLayout)moduleOverviewRows.getChildAt(moduleOverviewRows.getChildCount()-1);
        if(last==null||!twoColumns||last.getChildCount()>=2){
            last=new LinearLayout(this);last.setBaselineAligned(false);
            LinearLayout.LayoutParams rowParams=new LinearLayout.LayoutParams(-1,-2);rowParams.topMargin=dp(5);moduleOverviewRows.addView(last,rowParams);
        }
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(0,-1,1f);
        if(last.getChildCount()>0)lp.setMarginStart(dp(5));
        last.addView(tile,lp);
        TextView name=heading(SettingsPresentation.moduleTitle(title),14);name.setBreakStrategy(android.graphics.text.LineBreaker.BREAK_STRATEGY_SIMPLE);
        LinearLayout top=new LinearLayout(this);top.setGravity(Gravity.CENTER_VERTICAL);tile.addView(top);
        ImageView moduleIcon=new ImageView(this);moduleIcon.setImageDrawable(new NavIcon(SettingsPresentation.moduleIcon(title)));moduleIcon.setBackground(rounded(0x40375570,0x405e7893,12));moduleIcon.setPadding(dp(8),dp(8),dp(8),dp(8));top.addView(moduleIcon,new LinearLayout.LayoutParams(dp(38),dp(38)));
        View dot=new View(this);dot.setBackground(rounded(ready?0xff80dfb4:0xff8998af,0,8));LinearLayout.LayoutParams dotLp=new LinearLayout.LayoutParams(dp(8),dp(8));View gap=new View(this);top.addView(gap,new LinearLayout.LayoutParams(0,1,1));top.addView(dot,dotLp);
        name.setPadding(0,dp(10),0,0);tile.addView(name);
        if(!SettingsPresentation.moduleTitle(title).equals(title))tile.addView(label(title,11,MUTED));
        TextView detail=label(value,12,ready?0xff80dfb4:MUTED);detail.setPadding(0,dp(4),0,0);tile.addView(detail);
    }

    private void buildGithubPanel(LinearLayout parent){
        LinearLayout card=section(parent,"GitHub",12);
        githubStatus=label("Не подключён",14,MUTED);card.addView(githubStatus);
        githubLastResult=label("",12,MUTED);githubLastResult.setTextIsSelectable(true);card.addView(githubLastResult);
        githubToken=new EditText(this);githubToken.setHint("Personal Access Token");
        githubToken.setSingleLine(true);githubToken.setSaveEnabled(false);githubToken.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        githubToken.setInputType(android.text.InputType.TYPE_CLASS_TEXT|android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD|android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        card.addView(githubToken);
        githubConnect=action("Подключить");card.addView(githubConnect);
        githubBrowser=action("Войти через GitHub");card.addView(githubBrowser);
        githubBrowser.setOnClickListener(v->startGithubBrowserLogin());
        githubManual=action("Войти с токеном");card.addView(githubManual);
        githubManual.setOnClickListener(v->{if(githubAccountBusy)return;githubManualVisible=!githubManualVisible;renderGithubAccount();});

        githubDisconnect=action("Отключить аккаунт");card.addView(githubDisconnect);
        githubEnabled=new CheckBox(this);githubEnabled.setText("Разрешить Еве читать и предлагать правки");githubEnabled.setTextColor(TEXT);card.addView(githubEnabled);
        card.addView(label("Доступны репозитории аккаунта. Привязка выбирается в проекте. Код может передаваться выбранной модели. Публикация зависит от режима работы в чате. Публичные сетевые инструменты в этом режиме отключены.",12,MUTED));
        githubEnabled.setOnCheckedChangeListener((button,checked)->{
            boolean enabled=checked&&!githubSession.isEmpty();
            if(getPreferences(0).getBoolean("use_github_account",false)&&!enabled){
                boolean cleared=chatAccessPreferences().edit().clear().commit();
                for(ChatRuntime run:chats.values()){
                    run.accessMode.reset();if(!cleared)accessPersistenceFailed.add(run.id);
                }
            }
            getPreferences(0).edit().putBoolean("use_github_account",enabled).apply();restoreChatAccess();
        });
        githubConnect.setOnClickListener(v->connectGithub());
        githubDisconnect.setOnClickListener(v->{
            if(githubAccountBusy||anyChatWork())return;
            try{GithubAccount.disconnect(this);chatAccessPreferences().edit().clear().commit();getPreferences(0).edit().putBoolean("use_github_account",false).remove("github_last_result").apply();renderGithubAccount();}
            catch(Exception e){githubStatus.setText("Не удалось отключить аккаунт");if(githubSettingsSummary!=null)githubSettingsSummary.run();}
        });
        styleSection(card);stylePrimaryButton(githubBrowser);renderGithubAccount();foldSection(card,false,()->githubStatus.getText().toString(),refresh->githubSettingsSummary=refresh);
    }
    private void renderGithubAccount(){
        githubSession="";boolean connected=false;
        try{
            GithubAccount account=GithubAccount.load(this);
            if(account!=null){
                JSONObject scope=new JSONObject(account.scope);githubSession=account.session;connected=true;
                githubStatus.setText("@"+scope.getString("login")+" · Аккаунт подключён");
            }else githubStatus.setText("Не подключён");
        }catch(Exception e){githubStatus.setText("Учётные данные недоступны");}
        boolean manual=!connected&&githubManualVisible;
        githubToken.setText("");githubToken.setVisibility(manual?View.VISIBLE:View.GONE);
        githubConnect.setVisibility(manual?View.VISIBLE:View.GONE);githubDisconnect.setVisibility(connected?View.VISIBLE:View.GONE);
        githubBrowser.setVisibility(connected?View.GONE:View.VISIBLE);
        githubBrowser.setEnabled(GithubDeviceLogin.configured(BuildConfig.GITHUB_OAUTH_CLIENT_ID)&&!githubAccountBusy);
        githubManual.setVisibility(connected?View.GONE:View.VISIBLE);githubManual.setEnabled(!githubAccountBusy);
        githubManual.setText(manual?"Скрыть ручной вход":"Войти с токеном");
        if(!connected&&!GithubDeviceLogin.configured(BuildConfig.GITHUB_OAUTH_CLIENT_ID))
            githubStatus.setText("Вход через браузер ещё не настроен в сборке");
        githubEnabled.setEnabled(connected);githubEnabled.setChecked(connected&&getPreferences(0).getBoolean("use_github_account",false));
        restoreChatAccess();
        githubLastResult.setText(connected?getPreferences(0).getString("github_last_result",""):"");
        githubLastResult.setVisibility(githubLastResult.length()==0?View.GONE:View.VISIBLE);
        if(githubSettingsSummary!=null)githubSettingsSummary.run();
    }
    private void startGithubBrowserLogin(){
        if(githubAccountBusy||anyChatWork()||!tlsVerifierReady)return;
        if(!GithubDeviceLogin.configured(BuildConfig.GITHUB_OAUTH_CLIENT_ID)){githubStatus.setText("Вход через браузер не настроен в сборке");return;}
        GithubDeviceLogin login=new GithubDeviceLogin(BuildConfig.GITHUB_OAUTH_CLIENT_ID);
        githubLogin=login;setGithubBusy(true);githubBrowser.setEnabled(false);githubManual.setEnabled(false);githubConnect.setEnabled(false);
        githubStatus.setText("Подготовка входа…");
        new Thread(()->{
            try{
                GithubDeviceLogin.Tokens tokens=login.login(code->runOnUiThread(()->{
                    if(isDestroyed()||login.cancelled()||githubLogin!=login)return;
                    showGithubLoginCode(login,code);
                }));
                if(login.cancelled())return;
                String response=NativeBridge.githubAccountRequest(getFilesDir().getAbsolutePath(),"identity",tokens.access,"","");
                runOnUiThread(()->{
                    if(isDestroyed()||githubLogin!=login||login.cancelled())return;
                    try{
                        if(response==null||!response.startsWith("OK\n"))throw new IllegalStateException();
                        GithubAccount.save(this,tokens,new JSONObject(response.substring(3)));
                        getPreferences(0).edit().putBoolean("use_github_account",false).remove("github_last_result").apply();
                        finishGithubLogin(login,"");
                    }catch(Exception e){finishGithubLogin(login,"Не удалось проверить аккаунт GitHub");}
                });
            }catch(Exception|LinkageError e){
                String notice=e instanceof Exception?GithubDeviceLogin.loginError((Exception)e):"Вход не завершён. Попробуйте ещё раз.";
                runOnUiThread(()->{if(!isDestroyed()&&githubLogin==login)finishGithubLogin(login,notice);});
            }
        }).start();
    }
    private void showGithubLoginCode(GithubDeviceLogin login,String code){
        LinearLayout content=vertical();content.setPadding(dp(20),dp(12),dp(20),dp(8));
        content.addView(label("Одноразовый код GitHub",14,MUTED));
        TextView value=heading(code,28);value.setTextIsSelectable(true);content.addView(value);
        content.addView(label("Подтвердите вход в браузере, затем вернитесь в Еву. Запрашивается доступ к репозиториям и изменению файлов GitHub Actions.",13,TEXT));
        Button open=action("Открыть GitHub");content.addView(open);stylePrimaryButton(open);
        open.setOnClickListener(v->{
            android.content.ClipboardManager clipboard=(android.content.ClipboardManager)getSystemService(CLIPBOARD_SERVICE);
            if(clipboard!=null){android.content.ClipData clip=android.content.ClipData.newPlainText("GitHub device code",code);android.os.PersistableBundle extras=new android.os.PersistableBundle();extras.putBoolean("android.content.extra.IS_SENSITIVE",true);clip.getDescription().setExtras(extras);clipboard.setPrimaryClip(clip);}
            try{startActivity(new Intent(Intent.ACTION_VIEW,Uri.parse(GithubDeviceLogin.VERIFY_URL)));}
            catch(android.content.ActivityNotFoundException e){githubStatus.setText("Браузер недоступен");}
        });
        githubLoginDialog=new EvaDialogBuilder().setTitle("Вход через GitHub").setView(content)
            .setNegativeButton("Отмена",(d,w)->finishGithubLogin(login,"Вход отменён")).setCancelable(false).create();
        githubLoginDialog.show();open.performClick();
        githubStatus.setText("Ожидается подтверждение GitHub");
    }
    private void dismissGithubLoginDialog(){if(githubLoginDialog!=null){githubLoginDialog.dismiss();githubLoginDialog=null;}}
    private void finishGithubLogin(GithubDeviceLogin login,String status){
        if(githubLogin!=login)return;
        login.cancel();githubLogin=null;setGithubBusy(false);dismissGithubLoginDialog();renderGithubAccount();
        githubConnect.setEnabled(true);
        if(!status.isEmpty())githubStatus.setText(status);
    }
    /** Project creation starts from one form; a verified repository supplies the default title. */
    private void showNewProjectDialog(){
        LinearLayout form=vertical();form.setPadding(dp(16),dp(8),dp(16),dp(8));
        EditText name=new EditText(this);name.setSingleLine(true);styleField(name);
        name.setHint(companionText("Название проекта (необязательно)","Project name (optional)"));
        name.setFilters(new android.text.InputFilter[]{new android.text.InputFilter.LengthFilter(80)});form.addView(name);
        TextView hint=label(companionText("Если оставишь название пустым, используем имя выбранного репозитория.","Leave the name empty to use the selected repository name."),13,MUTED);
        hint.setPadding(0,dp(6),0,dp(10));form.addView(hint);
        Button choose=action(companionText("Выбрать репозиторий","Choose repository"));stylePrimaryButton(choose);form.addView(choose);
        Button local=action(companionText("Создать без GitHub","Create without GitHub"));form.addView(local);
        Button create=action(companionText("Создать новый репозиторий","Create new repository"));form.addView(create);
        boolean connected=!githubSession.isEmpty();
        choose.setEnabled(connected);create.setEnabled(connected);
        if(!connected)form.addView(label(companionText("Для выбора репозитория войдите в GitHub в настройках.","Sign in to GitHub in Settings to choose a repository."),12,MUTED));
        EvaDialog dialog=new EvaDialogBuilder().setTitle(companionText("Новый проект","New project")).setView(form)
            .setNegativeButton(companionText("Отмена","Cancel"),null).create();
        choose.setOnClickListener(v->{
            if(anyChatWork()||githubAccountBusy||githubSession.isEmpty())return;
            String value=name.getText().toString().trim();dialog.dismiss();
            loadProjectRepositories(null,value,githubSession,1);
        });
        local.setOnClickListener(v->{
            if(anyChatWork()||githubAccountBusy)return;
            String value=name.getText().toString().trim();
            if(value.isEmpty()){name.setError(companionText("Укажите название проекта без GitHub","Enter a name for a project without GitHub"));return;}
            dialog.dismiss();finishProjectBinding(null,value,"","",0);
        });
        create.setOnClickListener(v->{
            if(anyChatWork()||githubAccountBusy||githubSession.isEmpty())return;
            String value=name.getText().toString().trim();dialog.dismiss();
            createProjectRepository(null,value,githubSession);
        });
        dialog.show();
    }
    private void projectGithubOptions(String projectId,String name){
        if(anyChatWork()||githubAccountBusy)return;
        if(githubSession.isEmpty()&&projectId==null){finishProjectBinding(null,name,"","",0);return;}
        if(githubSession.isEmpty()&&projectId!=null){
            projectGithubError("Войдите в GitHub в настройках, чтобы изменить привязку");return;
        }
        String[] options=githubSession.isEmpty()?new String[]{"Без GitHub"}:new String[]{"Без GitHub","Выбрать репозиторий","Создать репозиторий"};
        new EvaDialogBuilder().setTitle("Репозиторий проекта").setItems(options,(d,index)->{
            if(anyChatWork()||githubAccountBusy)return;
            if(index==0){finishProjectBinding(projectId,name,"","",0);return;}
            if(index==1)loadProjectRepositories(projectId,name,githubSession,1);
            else createProjectRepository(projectId,name,githubSession);
        }).setNegativeButton("Отмена",null).show();
    }
    private void finishProjectBinding(String projectId,String name,String repository,String branch,long accountId){
        rememberDraft();
        if(projectId==null){
            String resolved=ChatCatalog.newProjectName(name,repository);
            if(resolved.isEmpty()){projectGithubError(companionText("Укажите название проекта","Enter a project name"));return;}
            catalog.addProject(resolved,repository,branch,accountId);
        }
        else {
            ChatCatalog.Item previous=catalog.project(projectId);
            if(previous!=null&&(!previous.repository.equalsIgnoreCase(repository)||!previous.branch.equals(branch)||previous.githubAccountId!=accountId)){
                android.content.SharedPreferences.Editor edit=chatAccessPreferences().edit();
                ArrayList<ChatCatalog.Item> affected=catalog.chats(projectId);affected.addAll(catalog.archivedChats(projectId));
                for(ChatCatalog.Item chat:affected)edit.remove(chat.id);
                if(!edit.commit())for(ChatCatalog.Item chat:affected)accessPersistenceFailed.add(chat.id);
            }
            catalog.bindProject(projectId,repository,branch,accountId);
        }
        restoreDraft();restoreChatAccess();renderHome();
    }
    private void showGithubPicker(String title,ArrayList<String> entries,int page,int next,
                                  java.util.function.IntConsumer select,Runnable manual,
                                  java.util.function.IntConsumer load){
        LinearLayout content=vertical();content.setPadding(dp(16),dp(8),dp(16),dp(8));
        EditText search=new EditText(this);search.setSingleLine(true);search.setHint("Поиск на этой странице");content.addView(search);
        TextView info=label("",12,MUTED);content.addView(info);
        ListView list=new ListView(this);list.setDivider(null);list.setDividerHeight(0);
        content.addView(list,new LinearLayout.LayoutParams(-1,0,1));
        ArrayList<Integer> indices=new ArrayList<>();
        ArrayList<String> visible=new ArrayList<>();
        ArrayAdapter<String> adapter=new ArrayAdapter<String>(this,android.R.layout.simple_list_item_1,visible){
            @Override public View getView(int position,View convertView,android.view.ViewGroup parent){
                return menuChoice(getItem(position),"",false);
            }
        };
        list.setAdapter(adapter);
        Runnable filter=()->{
            indices.clear();visible.clear();String query=search.getText().toString();
            for(int i=0;i<entries.size();i++)if(GithubPicker.matches(entries.get(i),query)){indices.add(i);visible.add(entries.get(i));}
            adapter.notifyDataSetChanged();info.setText("Страница "+page+" · "+visible.size()+" из "+entries.size());
        };
        search.addTextChangedListener(new TextWatcher(){
            public void beforeTextChanged(CharSequence s,int start,int count,int after){}
            public void onTextChanged(CharSequence s,int start,int before,int count){filter.run();}
            public void afterTextChanged(Editable e){}
        });
        LinearLayout nav=new LinearLayout(this);
        Button prev=action("Назад"),more=action("Далее");nav.addView(prev,new LinearLayout.LayoutParams(0,-2,1));nav.addView(more,new LinearLayout.LayoutParams(0,-2,1));content.addView(nav);
        styleChatButton(prev);styleChatButton(more);prev.setEnabled(page>1);more.setEnabled(next>0);
        styleSection(content);
        EvaDialog dialog=new EvaDialogBuilder().setTitle(title).setView(content)
            .setNegativeButton("Отмена",null).setNeutralButton("Вручную",(d,w)->manual.run()).setPickerBody().create();
        list.setOnItemClickListener((parent,view,position,id)->{
            if(position<0||position>=indices.size())return;
            int index=indices.get(position);dialog.dismiss();select.accept(index);
        });
        prev.setOnClickListener(v->{dialog.dismiss();load.accept(page-1);});
        more.setOnClickListener(v->{dialog.dismiss();load.accept(next);});
        filter.run();dialog.show();
    }
    private void projectGithubError(String notice){
        Toast.makeText(this,notice,Toast.LENGTH_LONG).show();
    }
    private void loadProjectRepositories(String projectId,String name,String session,int page){
        if(githubAccountBusy||anyChatWork()||!session.equals(githubSession))return;
        setGithubBusy(true);
        new Thread(()->{
            String result;
            try{
                GithubAccount account=GithubAccount.require(this,session);
                result=NativeBridge.githubAccountRequest(getFilesDir().getAbsolutePath(),"repositories",account.token,Integer.toString(page),"");
            }catch(GithubDeviceLogin.ReauthRequired e){result="ERR\ngithub_auth_failed";}
            catch(Exception|LinkageError e){result=null;}
            final String response=result;
            runOnUiThread(()->{
                setGithubBusy(false);
                if(isDestroyed()||anyChatWork()||!session.equals(githubSession))return;
                try{
                    if(response==null||!response.startsWith("OK\n"))throw new IllegalStateException();
                    JSONObject data=new JSONObject(response.substring(3));JSONArray repos=data.getJSONArray("repositories");
                    ArrayList<String> labels=new ArrayList<>(),names=new ArrayList<>();
                    for(int i=0;i<repos.length();i++){
                        JSONObject r=repos.getJSONObject(i);String repository=r.getString("repository");names.add(repository);
                        labels.add(repository+(r.optBoolean("private")?" · Приватный":"")+(r.optBoolean("archived")?" · Архив":""));
                    }
                    showGithubPicker("Репозитории",labels,page,data.optInt("next_page",0),
                        index->loadProjectBranches(projectId,name,session,names.get(index),1),
                        ()->enterProjectRepository(projectId,name,session),
                        next->loadProjectRepositories(projectId,name,session,next));
                }catch(Exception e){projectGithubError(GithubPicker.error(response,"Не удалось загрузить репозитории"));}
            });
        }).start();
    }
    private void loadProjectBranches(String projectId,String name,String session,String repository,int page){
        if(githubAccountBusy||anyChatWork()||!session.equals(githubSession))return;
        setGithubBusy(true);
        new Thread(()->{
            String result;
            try{
                GithubAccount account=GithubAccount.require(this,session);
                String input=new JSONObject().put("repository",repository).put("page",page).toString();
                result=NativeBridge.githubAccountRequest(getFilesDir().getAbsolutePath(),"branches",account.token,account.scopeFor("",""),input);
            }catch(GithubDeviceLogin.ReauthRequired e){result="ERR\ngithub_auth_failed";}
            catch(Exception|LinkageError e){result=null;}
            final String response=result;
            runOnUiThread(()->{
                setGithubBusy(false);
                if(isDestroyed()||anyChatWork()||!session.equals(githubSession))return;
                try{
                    if(response==null||!response.startsWith("OK\n"))throw new IllegalStateException();
                    JSONObject data=new JSONObject(response.substring(3));JSONArray rows=data.getJSONArray("branches");
                    String defaultBranch=data.getString("default_branch");
                    ArrayList<String> labels=new ArrayList<>(),names=new ArrayList<>();
                    for(int i=0;i<rows.length();i++){
                        JSONObject row=rows.getJSONObject(i);String branch=row.getString("branch");names.add(branch);
                        labels.add(branch+(branch.equals(defaultBranch)?" · Основная":"")+(row.optBoolean("protected")?" · Защищена":""));
                    }
                    showGithubPicker(repository,labels,page,data.optInt("next_page",0),
                        index->verifyProjectRepository(projectId,name,session,repository,names.get(index)),
                        ()->enterProjectBranch(projectId,name,session,repository,defaultBranch),
                        next->loadProjectBranches(projectId,name,session,repository,next));
                }catch(Exception e){
                    projectGithubError(GithubPicker.error(response,"Не удалось загрузить ветки"));
                }
            });
        }).start();
    }
    private void enterProjectBranch(String projectId,String name,String session,String repository,String initial){
        EditText branch=new EditText(this);branch.setSingleLine(true);branch.setHint("Ветка");branch.setText(initial);styleField(branch);
        EvaDialog dialog=new EvaDialogBuilder().setTitle(repository).setView(branch)
            .setNegativeButton("Отмена",null).setPositiveButton("Подключить",null).create();
        dialog.setOnShowListener(d->dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).setOnClickListener(v->{
            String value=branch.getText().toString().trim();if(value.isEmpty()){branch.setError("Укажите ветку");return;}
            dialog.dismiss();verifyProjectRepository(projectId,name,session,repository,value);
        }));dialog.show();
    }
    private void enterProjectRepository(String projectId,String name,String session){
        LinearLayout content=vertical();content.setPadding(dp(16),dp(8),dp(16),dp(8));
        EditText repo=new EditText(this);repo.setSingleLine(true);repo.setHint("owner/repository");content.addView(repo);
        styleSection(content);
        EvaDialog dialog=new EvaDialogBuilder().setTitle("Репозиторий").setView(content)
            .setPositiveButton("Выбрать ветку",null).setNegativeButton("Отмена",null).create();
        dialog.setOnShowListener(d->dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE).setOnClickListener(v->{
            String value=repo.getText().toString().trim();if(value.isEmpty()){repo.setError("Укажите owner/repository");return;}
            dialog.dismiss();loadProjectBranches(projectId,name,session,value,1);
        }));dialog.show();
    }
    private void verifyProjectRepository(String projectId,String name,String session,String repository,String branch){
        if(repository.isEmpty()||branch.isEmpty()){projectGithubError("Укажите репозиторий и ветку");return;}
        runProjectGithub(projectId,name,session,"verify",repository,branch,false);
    }
    private void createProjectRepository(String projectId,String name,String session){
        LinearLayout content=vertical();content.setPadding(dp(16),dp(8),dp(16),dp(8));
        EditText repo=new EditText(this);repo.setSingleLine(true);repo.setHint("Название репозитория");repo.setText(name.replaceAll("[^A-Za-z0-9._-]+","-"));content.addView(repo);
        CheckBox privateRepo=new CheckBox(this);privateRepo.setText("Приватный репозиторий");privateRepo.setChecked(true);content.addView(privateRepo);
        content.addView(label("Будет создан новый репозиторий в вашем аккаунте с начальным README.",13,MUTED));
        new EvaDialogBuilder().setTitle("Создать репозиторий GitHub").setView(content)
            .setPositiveButton("Создать",(d,w)->runProjectGithub(projectId,name,session,"create_repository",repo.getText().toString().trim(),"",privateRepo.isChecked()))
            .setNegativeButton("Отмена",null).show();
    }
    private void runProjectGithub(String projectId,String name,String session,String action,String repository,String branch,boolean privateRepo){
        if(githubAccountBusy||anyChatWork()||!session.equals(githubSession))return;
        if(repository.isEmpty()){projectGithubError("Укажите название репозитория");return;}
        setGithubBusy(true);
        new Thread(()->{
            String result=null;long id=0;
            try{
                GithubAccount account=GithubAccount.require(this,session);id=new JSONObject(account.scope).getLong("id");
                String scope=action.equals("verify")?new JSONObject().put("repository",repository).put("branch",branch).toString():account.scopeFor("","");
                String plan=action.equals("create_repository")?new JSONObject().put("name",repository).put("private",privateRepo).toString():"";
                result=NativeBridge.githubAccountRequest(getFilesDir().getAbsolutePath(),action,account.token,scope,plan);
            }catch(Exception|LinkageError e){result=null;}
            final String response=result;final long accountId=id;
            runOnUiThread(()->{
                setGithubBusy(false);
                if(isDestroyed()||!session.equals(githubSession))return;
                try{
                    if(response==null||!response.startsWith("OK\n"))throw new IllegalStateException();
                    JSONObject data=new JSONObject(response.substring(3));
                    if(action.equals("verify")&&data.getLong("id")!=accountId)throw new IllegalStateException();
                    if(anyChatWork())throw new IllegalStateException();
                    finishProjectBinding(projectId,name,data.getString("repository"),data.getString("branch"),accountId);
                }catch(Exception e){projectGithubError(action.equals("create_repository")?"Создание не подтверждено. Проверьте GitHub перед повтором.":GithubPicker.error(response,"Не удалось подключить репозиторий"));}
            });
        }).start();
    }
    @Override protected void onDestroy(){
        coreHandler.removeCallbacks(taskListTick);coreHandler.removeCallbacks(taskDetailTick);
        coreHandler.removeCallbacks(chatQuotaTick);
        if(githubLogin!=null){githubLogin.cancel();githubLogin=null;}
        dismissGithubLoginDialog();
        super.onDestroy();
    }
    private void connectGithub(){
        if(githubAccountBusy||anyChatWork()||!tlsVerifierReady)return;
        String token=githubToken.getText().toString().trim();
        if(token.isEmpty()){githubStatus.setText("Укажите токен GitHub");return;}
        setGithubBusy(true);githubConnect.setEnabled(false);githubStatus.setText("Проверка GitHub…");
        new Thread(()->{
            String result;
            try{
                result=NativeBridge.githubAccountRequest(getFilesDir().getAbsolutePath(),"identity",token,"","");
                if(result!=null&&result.startsWith("OK\n")){
                    GithubAccount.save(this,token,new JSONObject(result.substring(3)));
                    getPreferences(0).edit().putBoolean("use_github_account",false).remove("github_last_result").commit();
                }
            }catch(Exception|LinkageError e){result=null;}
            final String response=result;
            runOnUiThread(()->{
                setGithubBusy(false);if(isDestroyed())return;githubConnect.setEnabled(true);
                if(response!=null&&response.startsWith("OK\n"))renderGithubAccount();
                else githubStatus.setText(response!=null&&response.startsWith("ERR\n")?response.substring(4):"Не удалось подключиться");
            });
        }).start();
    }
    private void reviewGithub(ChatSendQueue.Item item,JSONObject plan,View anchor){reviewGithub(ui,item,plan,anchor);}
    private void reviewGithub(ChatRuntime run,ChatSendQueue.Item item,JSONObject plan,View anchor){
        if(!item.chatId.equals(run.id)||item.githubSession.isEmpty()||!item.githubSession.equals(githubSession)){
            EvaTaskNotice.post(getApplicationContext(),item.chatId,item.turnId,EvaTaskNotice.Kind.ATTENTION);
            startNextMessage();return;
        }
        run.githubReview=true;run.githubPublishing=false;run.githubReviewItem=item;updateQueueUi(run);
        if(ui==run)closeComposerMenu();
        final String approved=plan.toString();
        LinearLayout card=vertical();card.setPadding(dp(14),dp(12),dp(14),dp(12));card.setBackground(glass());
        run.githubReviewCard=card;
        card.addView(heading("Изменения GitHub",18));
        TextView destination=label(visibleReviewText(plan.optString("repository")+" / "+plan.optString("branch")),14,0xffd5e0f5);
        destination.setTextIsSelectable(true);card.addView(destination);
        run.githubReviewState=label("Проверяем исходные файлы…",13,MUTED);card.addView(run.githubReviewState);
        run.githubReviewBody=vertical();card.addView(run.githubReviewBody,new LinearLayout.LayoutParams(-1,-2));
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(8);
        int index=anchor==null?-1:run.messages.indexOfChild(anchor);
        run.messages.addView(card,index<0?run.messages.getChildCount():index+1,lp);
        Button cancel=action("Отменить");run.githubReviewBody.addView(cancel);
        cancel.setOnClickListener(v->{if(run.githubReviewCard==card&&!run.githubPublishing)finishGithubReview(run,"Отменено. Изменения не опубликованы.");});
        if(item.githubRepository.isEmpty()||!item.githubRepository.equalsIgnoreCase(plan.optString("repository"))||!item.githubBranch.equals(plan.optString("branch"))){
            finishGithubReview(run,"Публикация заблокирована: выберите нужный репозиторий и ветку в проекте.");
            return;
        }
        card.post(()->{if(ui==run&&run.githubReviewCard==card)card.requestRectangleOnScreen(new android.graphics.Rect(0,0,card.getWidth(),card.getHeight()),false);});
        try{EvaBackgroundService.execute(getApplicationContext(),()->{
            String result;
            try{
                if(!getPreferences(0).getBoolean("use_github_account",false))throw new IllegalStateException();
                GithubAccount account=GithubAccount.require(this,item.githubSession);
                result=NativeBridge.githubAccountRequestWithTurn(getFilesDir().getAbsolutePath(),"preview",account.token,scopeForTurn(account,item),approved,item.chatId,item.turnId);
            }catch(GithubDeviceLogin.ReauthRequired e){result="ERR\ngithub_auth_failed";}
            catch(Exception|LinkageError e){result=null;}
            final String response=result;
            runOnUiThread(()->{
                if(isDestroyed()||run.githubReviewCard!=card||!run.githubReview)return;
                if(!item.githubSession.equals(githubSession)){finishGithubReview(run,"GitHub: аккаунт изменился");return;}
                try{
                    if(response==null||!response.startsWith("OK\n"))throw new IllegalStateException();
                    JSONObject data=new JSONObject(response.substring(3));
                    if(!data.getString("repository").equals(plan.getString("repository"))
                        ||!data.getString("branch").equals(plan.getString("branch"))
                        ||!data.getString("base_sha").equals(plan.getString("base_sha")))throw new IllegalStateException();
                    showGithubDiff(run,item,plan,data,approved);
                }catch(Exception e){
                    finishGithubReview(run,GithubPicker.error(response,"GitHub: не удалось проверить изменения. Публикация отменена."));
                }
            });
        });}catch(RuntimeException failure){
            finishGithubReview(run,companionText("Не удалось запустить проверку GitHub.","Could not start GitHub review."));
        }
    }
    private void showGithubDiff(ChatRuntime run,ChatSendQueue.Item item,JSONObject plan,JSONObject data,String approved)throws JSONException{
        JSONArray files=data.getJSONArray("files");
        if(files.length()==0||files.length()!=plan.getJSONArray("files").length())throw new JSONException("Invalid review");
        LinearLayout content=run.githubReviewBody;
        if(content==null)throw new JSONException("Review card unavailable");
        content.removeAllViews();
        String commitMessage=visibleReviewText(data.getString("message"));
        TextView subject=label(commitMessage.split("\\r?\\n",2)[0],15,TEXT);
        subject.setMaxLines(2);subject.setEllipsize(android.text.TextUtils.TruncateAt.END);content.addView(subject);
        Button technical=action("Подробности коммита ▾");content.addView(technical);
        TextView base=label(commitMessage+"\n\nHEAD: "+visibleReviewText(plan.getString("base_sha")),12,MUTED);
        base.setTextIsSelectable(true);base.setVisibility(View.GONE);content.addView(base);
        technical.setOnClickListener(v->{boolean open=base.getVisibility()!=View.VISIBLE;base.setVisibility(open?View.VISIBLE:View.GONE);technical.setText(open?"Подробности коммита ▴":"Подробности коммита ▾");});
        long additions=0,deletions=0;
        String[] names=new String[files.length()];
        CharSequence[] diffs=new CharSequence[files.length()];
        for(int i=0;i<files.length();i++){
            JSONObject file=files.getJSONObject(i);
            if(!file.getString("path").equals(plan.getJSONArray("files").getJSONObject(i).getString("path")))throw new JSONException("Invalid review file");
            String status=file.getString("status");
            String caption;
            switch(status){
                case "create":caption="Новый";break;
                case "delete":caption="Удаление";break;
                case "modify":caption="Изменён";break;
                case "unchanged":caption="Без изменений";break;
                default:throw new JSONException("Invalid review status");
            }
            additions+=file.getInt("additions");deletions+=file.getInt("deletions");
            names[i]=visibleReviewText(file.getString("path"))+" · "+caption+" · +"+file.getInt("additions")+" / −"+file.getInt("deletions");
            android.text.SpannableStringBuilder diff=new android.text.SpannableStringBuilder();
            if(file.getBoolean("coarse"))diff.append("Большой блок: сравнение показывает полную замену блока.\n\n");
            JSONArray lines=file.getJSONArray("lines");
            for(int j=0;j<lines.length();j++){
                JSONObject row=lines.getJSONObject(j);String kind=row.getString("kind");
                if(!kind.equals("+")&&!kind.equals("-"))throw new JSONException("Invalid diff");
                int start=diff.length();
                diff.append(kind).append(" ").append(Integer.toString(row.getInt(kind.equals("+")?"new":"old"))).append("  ");
                diff.append(visibleReviewText(GithubReviewText.line(row.getString("text")))).append("\n");
                diff.setSpan(new android.text.style.ForegroundColorSpan(kind.equals("+")?0xff80dfb4:0xffffa3a3),start,diff.length(),android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            }
            if(lines.length()==0)diff.append("Нет изменённых строк. Операция: ").append(caption);
            diffs[i]=diff;
        }
        run.githubReviewState.setText(files.length()+" файл(ов) · +"+additions+" / −"+deletions+" · Ожидает подтверждения");
        LinearLayout card=run.githubReviewCard;
        TextView detail=label("",12,TEXT);detail.setTypeface(android.graphics.Typeface.MONOSPACE);detail.setTextIsSelectable(true);
        detail.setPadding(dp(10),dp(8),dp(10),dp(8));detail.setBackground(rounded(0xff111a29,0x405b7397,ROW_RADIUS));
        LinearLayout diffArea=vertical();diffArea.setVisibility(View.GONE);
        ArrayList<Button> fileButtons=new ArrayList<>();
        int[] selected={-1},page={0};
        LinearLayout paging=new LinearLayout(this);
        Button previous=action("‹ Назад"),next=action("Далее ›");
        TextView pageInfo=label("",12,MUTED);pageInfo.setGravity(android.view.Gravity.CENTER);
        paging.addView(previous,new LinearLayout.LayoutParams(0,-2,1));paging.addView(pageInfo,new LinearLayout.LayoutParams(0,-1,1));paging.addView(next,new LinearLayout.LayoutParams(0,-2,1));
        diffArea.addView(detail,new LinearLayout.LayoutParams(-1,-2));diffArea.addView(paging,new LinearLayout.LayoutParams(-1,-2));
        Runnable renderDiff=()->{
            if(selected[0]<0){diffArea.setVisibility(View.GONE);return;}
            CharSequence full=diffs[selected[0]];
            java.util.List<Integer> boundaries=GithubDiffPages.boundaries(full);
            int count=boundaries.size()-1;page[0]=Math.max(0,Math.min(page[0],count-1));
            detail.setText(full.subSequence(boundaries.get(page[0]),boundaries.get(page[0]+1)));
            pageInfo.setText((page[0]+1)+" / "+count);previous.setEnabled(page[0]>0);next.setEnabled(page[0]+1<count);
            paging.setVisibility(count>1?View.VISIBLE:View.GONE);diffArea.setVisibility(View.VISIBLE);
        };
        previous.setOnClickListener(v->{page[0]--;renderDiff.run();});next.setOnClickListener(v->{page[0]++;renderDiff.run();});
        for(int i=0;i<names.length;i++){
            final int fileIndex=i;Button fileButton=action("▸ "+names[i]);fileButton.setGravity(android.view.Gravity.START|android.view.Gravity.CENTER_VERTICAL);
            fileButton.setMinWidth(0);fileButton.setMinimumWidth(0);fileButtons.add(fileButton);content.addView(fileButton,new LinearLayout.LayoutParams(-1,-2));
            fileButton.setOnClickListener(v->{
                selected[0]=selected[0]==fileIndex?-1:fileIndex;page[0]=0;
                for(int k=0;k<fileButtons.size();k++)fileButtons.get(k).setText((selected[0]==k?"▾ ":"▸ ")+names[k]);
                renderDiff.run();
            });
        }
        content.addView(diffArea,new LinearLayout.LayoutParams(-1,-2));
        LinearLayout actions=new LinearLayout(this);
        Button cancel=action("Отменить"),publish=action("Опубликовать");
        actions.addView(cancel,new LinearLayout.LayoutParams(0,-2,1));
        LinearLayout.LayoutParams publishLp=new LinearLayout.LayoutParams(0,-2,1.4f);publishLp.leftMargin=dp(8);actions.addView(publish,publishLp);
        content.addView(actions,new LinearLayout.LayoutParams(-1,-2));styleSection(content);stylePrimaryButton(publish);
        cancel.setOnClickListener(v->{if(run.githubReviewCard==card&&!run.githubPublishing)finishGithubReview(run,"Отменено. Изменения не опубликованы.");});
        publish.setOnClickListener(v->{if(run.githubReviewCard==card&&!run.githubPublishing)publishGithub(run,item,approved);});
        // Full mode still requires native preview and the frozen grant and target.
        restoreChatAccess(run);
        if(item.chatId.equals(run.id)&&item.githubSession.equals(githubSession)
            &&run.accessMode.allowsAutomaticPublish(item.accessGrant,item.githubRepository,item.githubBranch,plan.getString("repository"),plan.getString("branch"))){
            publishGithub(run,item,approved);
        }else EvaTaskNotice.post(getApplicationContext(),item.chatId,item.turnId,EvaTaskNotice.Kind.REVIEW);
    }
    private static String visibleReviewText(String text){
        StringBuilder safe=new StringBuilder(text.length());
        for(int i=0;i<text.length();){
            int cp=text.codePointAt(i);i+=Character.charCount(cp);
            if((Character.isISOControl(cp)&&cp!='\n'&&cp!='\r'&&cp!='\t')||Character.getType(cp)==Character.FORMAT){
                safe.append(String.format(java.util.Locale.ROOT,"[U+%04X]",cp));
            }else safe.appendCodePoint(cp);
        }
        return safe.toString();
    }
    private void publishGithub(ChatRuntime run,ChatSendQueue.Item item,String plan){
        if(!run.githubReview||run.githubPublishing||run.githubReviewCard==null||run.githubReviewItem!=item||!run.id.equals(item.chatId))return;
        if(!item.githubSession.equals(githubSession)||!getPreferences(0).getBoolean("use_github_account",false)){
            finishGithubReview(run,companionText("GitHub: доступ отозван","GitHub: access revoked"));return;
        }
        run.githubPublishing=true;updateQueueUi(run);
        EvaTaskNotice.clearChat(getApplicationContext(),item.chatId);
        run.githubReviewState.setText("Публикуем проверенные изменения…");
        run.githubReviewBody.removeAllViews();
        try{EvaBackgroundService.execute(getApplicationContext(),()->{
            String result;
            boolean enteredNative=false;
            try{
                if(!getPreferences(0).getBoolean("use_github_account",false))throw new IllegalStateException();
                GithubAccount account=GithubAccount.require(this,item.githubSession);
                String scope=scopeForTurn(account,item);
                enteredNative=true;
                result=NativeBridge.githubAccountRequestWithTurn(getFilesDir().getAbsolutePath(),"publish",account.token,scope,plan,item.chatId,item.turnId);
            }catch(GithubDeviceLogin.ReauthRequired e){result="ERR\nСессия истекла. Войдите в GitHub повторно.";}
            catch(Exception|LinkageError e){result=null;}
            if(!enteredNative)saveChatOutcome(item,"rejected");
            final String response=result;
            String message="GitHub: результат не подтверждён. Проверьте ветку перед повтором.";
            if(response!=null&&response.startsWith("OK\n")){
                try{JSONObject value=new JSONObject(response.substring(3));message="GitHub: commit и push выполнены\n"+value.getString("url")+
                    (value.optBoolean("readback_verified")?"\nСодержимое и состав изменений проверены.":"\nНезависимая проверка содержимого ещё не подтверждена.");
                }catch(JSONException ignored){}
            }else if(response!=null&&response.startsWith("ERR\n"))message="GitHub: "+GithubPicker.error(response,response.substring(4))+"\n"+response.substring(4)+"\nПроверьте ветку перед повтором.";
            final String notice=message;
            EvaTaskNotice.post(getApplicationContext(),item.chatId,item.turnId,
                notice.startsWith("GitHub: commit и push выполнены")?EvaTaskNotice.Kind.PUBLISHED:EvaTaskNotice.Kind.ATTENTION);
            try{
                GithubAccount.requireSession(this,item.githubSession);
                getPreferences(0).edit().putString("github_last_result",notice).commit();
            }catch(Exception ignored){}
            runOnUiThread(()->{
                if(isDestroyed())return;
                githubLastResult.setText(notice);githubLastResult.setVisibility(View.VISIBLE);
                LinearLayout resultCard=run.githubReviewCard;
                finishGithubReview(run,notice);
                if(resultCard!=null&&notice.startsWith("GitHub: commit и push выполнены")&&response!=null){
                    try{
                        JSONObject published=new JSONObject(response.substring(3));
                        addGithubCi(resultCard,item.chatId,item.githubRepository,item.githubBranch,published.getString("sha"),item.turnId,true);
                    }catch(JSONException ignored){}
                }
            });
        });}catch(RuntimeException failure){
            run.githubPublishing=false;
            finishGithubReview(run,companionText("Не удалось запустить публикацию GitHub.","Could not start GitHub publication."));
        }
    }
    private void finishGithubReview(ChatRuntime run,String message){
        if(!run.githubPublishing&&run.githubReviewItem!=null){
            EvaTaskNotice.clear(getApplicationContext(),run.githubReviewItem.chatId,run.githubReviewItem.turnId);
            boolean saved=saveChatOutcome(run.githubReviewItem,message.startsWith("Отменено")?"cancelled":"rejected");
            if(!saved)message+="\nНе удалось сохранить статус.";
        }
        ChatSendQueue.Item finishedItem=run.githubReviewItem;
        boolean retryable=!message.startsWith("Отменено")&&!message.startsWith("GitHub: commit и push выполнены");
        run.githubReviewItem=null;run.githubReview=false;run.githubPublishing=false;
        if(!isDestroyed()){
            if(run.githubReviewState!=null){
                run.githubReviewState.setText(message);run.githubReviewState.setTextIsSelectable(true);
                run.githubReviewState.setTextColor(message.startsWith("GitHub: commit и push выполнены")?0xff80dfb4:TEXT);
                run.githubReviewBody.removeAllViews();
                if(retryable&&finishedItem!=null)addGithubRetry(run.githubReviewBody,finishedItem.chatId,finishedItem.turnId);
            }
            run.githubReviewCard=null;run.githubReviewState=null;run.githubReviewBody=null;
            updateQueueUi(run);startNextMessage();
        }
    }
    private void copyChatMessage(String body){
        android.content.ClipboardManager clipboard=(android.content.ClipboardManager)getSystemService(CLIPBOARD_SERVICE);
        if(clipboard==null){Toast.makeText(this,"Буфер обмена недоступен",Toast.LENGTH_SHORT).show();return;}
        android.content.ClipData clip=android.content.ClipData.newPlainText("Сообщение Евы",body);
        android.os.PersistableBundle extras=new android.os.PersistableBundle();
        extras.putBoolean("android.content.extra.IS_SENSITIVE",true);
        clip.getDescription().setExtras(extras);
        clipboard.setPrimaryClip(clip);
        if(android.os.Build.VERSION.SDK_INT<33)Toast.makeText(this,"Сообщение скопировано",Toast.LENGTH_SHORT).show();
    }
    private long diagnosticSince;
    private static final int DEVELOPER_REPORT_EXPORT_REQUEST=6042;
    private static final java.util.concurrent.atomic.AtomicLong DEVELOPER_REPORT_GENERATION=new java.util.concurrent.atomic.AtomicLong();
    private static final Object DEVELOPER_REPORT_EXPORT_LOCK=new Object();
    private String pendingDeveloperReport;
    private long pendingDeveloperGeneration;
    private void chooseTechnicalPeriod(EvaDialogBuilder dialogBuilder,String action,java.util.function.LongConsumer selectedPeriod){
        String[] periods={lr("Последний час","Last hour"),lr("Последние 24 часа","Last 24 hours"),lr("Последние 7 дней","Last 7 days"),lr("Весь доступный журнал","All available logs")};
        long[] durations={3600000L,86400000L,604800000L,0L};
        final int[] selected={1};
        RadioGroup choices=new RadioGroup(this);choices.setOrientation(RadioGroup.VERTICAL);
        for(int i=0;i<periods.length;i++){
            RadioButton row=new RadioButton(this);row.setId(View.generateViewId());row.setText(periods[i]);
            final int index=i;
            choices.addView(row,new RadioGroup.LayoutParams(-1,-2));
            row.setOnClickListener(v->selected[0]=index);
            if(i==selected[0])choices.check(row.getId());
        }
        dialogBuilder.setView(choices)
            .setNegativeButton(lr("Отмена","Cancel"),null)
            .setPositiveButton(action,(dialog,which)->{
                long duration=durations[selected[0]];
                selectedPeriod.accept(duration==0?0:Math.max(0,System.currentTimeMillis()-duration));
            }).show();
    }
    private void chooseDiagnosticPeriod(boolean save){
        chooseTechnicalPeriod(new EvaDialogBuilder().setTitle(lr("Период системных логов","System log period")),save?lr("Сохранить","Save"):lr("Поделиться","Share"),since->{
            diagnosticSince=since;
            if(save){
                Intent intent=new Intent(Intent.ACTION_CREATE_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);intent.setType("text/markdown");
                intent.putExtra(Intent.EXTRA_TITLE,"EvoHime-diagnostics-"+System.currentTimeMillis()+".md");
                try{startActivityForResult(intent,DiagnosticLog.EXPORT_REQUEST);}
                catch(android.content.ActivityNotFoundException e){Toast.makeText(this,"Нет приложения для сохранения файла",Toast.LENGTH_LONG).show();}
            }else shareSystemDiagnostics(diagnosticSince);
        });
    }
    private void chooseDeveloperReportPeriod(){
        chooseTechnicalPeriod(new EvaDialogBuilder().setTitle(lr("Период технического отчёта","Technical report period")),lr("Предпросмотр","Preview"),this::prepareDeveloperReport);
    }
    private void prepareDeveloperReport(long since){
        final long generation=DEVELOPER_REPORT_GENERATION.incrementAndGet();
        new Thread(()->{
            String markdown=null;
            try{
                String reply=NativeBridge.developerReport(getFilesDir().getAbsolutePath(),since);
                if(reply==null||!reply.startsWith("OK\n")||reply.length()>1024*1024)throw new IOException("Report unavailable");
                JSONObject report=new JSONObject(reply.substring(3));
                markdown="# EvoHime · "+lr("Технический отчёт","Technical report")+"\n\nAndroid "+BuildConfig.VERSION_NAME+
                    " · UTC "+java.time.Instant.now()+"\n\n"+
                    lr("Только локальные попытки выполнения в чатах. Последние 64 записи, до 30 дней. Модель указана лишь при подтверждении в каталоге провайдера; сведения о токенах и времени могут отсутствовать. Ожидание публикации не доказывает push. Отдельная история чатов и системные логи не включены.",
                        "Foreground chat attempts only. Last 64 records, up to 30 days. Model identifiers are included only after catalog observation; token and timing data may be unavailable. Publication pending does not prove a push. Chat history and system logs are excluded.")+
                    "\n\n```json\n"+report.toString(2)+"\n```\n";
                if(markdown.length()>1024*1024)throw new IOException("Report exceeds preview bound");
            }catch(IOException|JSONException|RuntimeException|LinkageError ignored){markdown=null;}
            final String preview=markdown;
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing()||generation!=DEVELOPER_REPORT_GENERATION.get())return;
                if(preview==null){Toast.makeText(this,lr("Не удалось подготовить отчёт","Could not prepare report"),Toast.LENGTH_LONG).show();return;}
                showDeveloperReportPreview(preview,generation);
            });
        }).start();
    }
    private void showDeveloperReportPreview(String report,long generation){
        LinearLayout content=vertical();
        content.addView(label(lr("Проверьте содержимое перед отправкой. Ничего не отправляется автоматически. Это весь подготовленный файл.", "Review the contents before sharing. Nothing is sent automatically. This is the complete prepared file."),12,MUTED));
        ScrollView scroll=new ScrollView(this);
        TextView text=label(report,12,TEXT);text.setTypeface(android.graphics.Typeface.MONOSPACE);text.setTextIsSelectable(true);
        scroll.addView(text,new ScrollView.LayoutParams(-1,-2));content.addView(scroll,new LinearLayout.LayoutParams(-1,dp(300)));
        new EvaDialogBuilder().setTitle(lr("Предпросмотр отчёта","Report preview")).setView(content)
            .setNegativeButton(lr("Закрыть","Close"),null)
            .setNeutralButton(lr("Сохранить","Save"),(dialog,which)->saveDeveloperReport(report,generation))
            .setPositiveButton(lr("Поделиться","Share"),(dialog,which)->shareDeveloperReport(report,generation)).show();
    }
    private void saveDeveloperReport(String report,long generation){
        if(generation!=DEVELOPER_REPORT_GENERATION.get())return;
        pendingDeveloperReport=report;pendingDeveloperGeneration=generation;
        Intent intent=new Intent(Intent.ACTION_CREATE_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);intent.setType("text/markdown");
        intent.putExtra(Intent.EXTRA_TITLE,"EvoHime-developer-report-"+System.currentTimeMillis()+".md");
        try{startActivityForResult(intent,DEVELOPER_REPORT_EXPORT_REQUEST);}
        catch(android.content.ActivityNotFoundException error){pendingDeveloperReport=null;Toast.makeText(this,lr("Не удалось открыть сохранение","Could not open save dialog"),Toast.LENGTH_LONG).show();}
    }
    private void shareDeveloperReport(String report,long generation){
        if(generation!=DEVELOPER_REPORT_GENERATION.get())return;
        new Thread(()->{
            Uri shared=null;
            synchronized(DEVELOPER_REPORT_EXPORT_LOCK){
                if(generation!=DEVELOPER_REPORT_GENERATION.get())return;
                try{shared=ChatExportProvider.write(getApplicationContext(),report,"developer");}catch(IOException|RuntimeException ignored){}
            }
            final Uri file=shared;
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing()||generation!=DEVELOPER_REPORT_GENERATION.get())return;
                if(file==null){Toast.makeText(this,lr("Не удалось подготовить файл","Could not prepare file"),Toast.LENGTH_LONG).show();return;}
                Intent send=new Intent(Intent.ACTION_SEND);send.setType(ChatExportProvider.MIME);send.putExtra(Intent.EXTRA_STREAM,file);
                send.setClipData(android.content.ClipData.newUri(getContentResolver(),"EvoHime developer report",file));send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                try{startActivity(Intent.createChooser(send,lr("Поделиться техническим отчётом","Share technical report")));}
                catch(android.content.ActivityNotFoundException|SecurityException error){Toast.makeText(this,lr("Нет приложения для отправки","No sharing application available"),Toast.LENGTH_LONG).show();}
            });
        }).start();
    }
    private void confirmClearDeveloperReports(){
        new EvaDialogBuilder().setTitle(lr("Очистить технические отчёты?","Clear technical reports?")).setDangerousPositive()
            .setMessage(lr("Будут удалены только локальные отчёты и их временные копии. Чаты и уже отправленные файлы не изменятся.","Only local technical reports and temporary copies will be removed. Chats and already shared files will not change."))
            .setNegativeButton(lr("Отмена","Cancel"),null).setPositiveButton(lr("Очистить","Clear"),(dialog,which)->{
                DEVELOPER_REPORT_GENERATION.incrementAndGet();pendingDeveloperReport=null;
                new Thread(()->{
                    boolean cleared=false;
                    try{
                        synchronized(DEVELOPER_REPORT_EXPORT_LOCK){
                            boolean history="OK".equals(NativeBridge.clearDeveloperReports(getFilesDir().getAbsolutePath()));
                            boolean cache=ChatExportProvider.clearDeveloperReports(getApplicationContext());cleared=history&&cache;
                        }
                    }catch(RuntimeException|LinkageError ignored){}
                    final boolean ok=cleared;
                    runOnUiThread(()->{if(!isDestroyed())Toast.makeText(this,ok?lr("Технические отчёты очищены","Technical reports cleared"):lr("Не удалось полностью очистить отчёты","Could not fully clear technical reports"),Toast.LENGTH_LONG).show();});
                }).start();
            }).show();
    }
    private void shareSystemDiagnostics(long since){
        new Thread(()->{
            Uri shared=null;
            try{
                ByteArrayOutputStream output=new ByteArrayOutputStream();
                DiagnosticLog.export(getFilesDir(),output,since);
                shared=ChatExportProvider.write(getApplicationContext(),output.toString("UTF-8"),"diagnostics");
            }catch(IOException|RuntimeException error){DiagnosticLog.recordException(error);}
            final Uri file=shared;
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing())return;
                if(file==null){Toast.makeText(this,"Не удалось подготовить логи",Toast.LENGTH_LONG).show();return;}
                Intent send=new Intent(Intent.ACTION_SEND);
                send.setType(ChatExportProvider.MIME);
                send.putExtra(Intent.EXTRA_STREAM,file);
                send.setClipData(android.content.ClipData.newUri(getContentResolver(),"EvoHime diagnostics",file));
                send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                try{startActivity(Intent.createChooser(send,"Поделиться системными логами"));}
                catch(android.content.ActivityNotFoundException|SecurityException e){Toast.makeText(this,"Нет приложения для отправки файла",Toast.LENGTH_LONG).show();}
            });
        }).start();
    }
    private void beginChatExport(){
        if(!ui.historyReady||chatExportBusy)return;
        final String id=catalog.chatId(),title=catalog.chatName(),project=catalog.projectName();
        chatExportBusy=true;updateExportAvailability();
        new Thread(()->{
            Uri shared=null;
            try{
                String reply=NativeBridge.exportChat(getFilesDir().getAbsolutePath(),id);
                if(reply==null||!reply.startsWith("OK\n"))throw new IOException("Chat export unavailable");
                JSONObject files=new JSONObject(reply.substring(3));
                ByteArrayOutputStream diagnostics=new ByteArrayOutputStream();
                DiagnosticLog.export(getFilesDir(),diagnostics);
                String markdown=ChatExportMarkdown.render(title,project,BuildConfig.VERSION_NAME,
                    java.time.Instant.now().toString(),files.getString("summary.md"),files.getString("chat.md"),
                    files.getString("events.jsonl"),diagnostics.toString("UTF-8"));
                shared=ChatExportProvider.write(getApplicationContext(),markdown);
            }catch(IOException|JSONException|RuntimeException|LinkageError ignored){}
            final Uri file=shared;
            runOnUiThread(()->{
                chatExportBusy=false;updateExportAvailability();
                if(isDestroyed()||isFinishing())return;
                if(file==null){Toast.makeText(this,"Не удалось подготовить чат",Toast.LENGTH_LONG).show();return;}
                Intent send=new Intent(Intent.ACTION_SEND);
                send.setType(ChatExportProvider.MIME);
                send.putExtra(Intent.EXTRA_STREAM,file);
                send.setClipData(android.content.ClipData.newUri(getContentResolver(),"EvoHime chat",file));
                send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                try{startActivity(Intent.createChooser(send,"Поделиться чатом"));}
                catch(android.content.ActivityNotFoundException|SecurityException e){
                    Toast.makeText(this,"Нет приложения для отправки файла",Toast.LENGTH_LONG).show();
                }
            });
        }).start();
    }
    private void updateExportAvailability(){
        if(chatExport==null)return;
        boolean enabled=ui.historyReady&&!chatExportBusy;
        chatExport.setEnabled(enabled);chatExport.setAlpha(enabled?1f:.45f);
    }
    @Override protected void onActivityResult(int requestCode,int resultCode,Intent data){
        super.onActivityResult(requestCode,resultCode,data);
        if(requestCode==ATTACH_DOCUMENT_REQUEST){receiveAttachmentDocuments(resultCode,data);return;}
        if(requestCode==ATTACH_PHOTO_REQUEST||requestCode==ATTACH_CAMERA_REQUEST){receiveChatImage(requestCode==ATTACH_CAMERA_REQUEST,resultCode,data);return;}
        if(requestCode==DEVELOPER_REPORT_EXPORT_REQUEST){
            final String report=pendingDeveloperReport;final long generation=pendingDeveloperGeneration;pendingDeveloperReport=null;
            if(resultCode!=RESULT_OK||data==null||data.getData()==null)return;
            if(report==null||generation!=DEVELOPER_REPORT_GENERATION.get()){Toast.makeText(this,lr("Предпросмотр устарел, сформируйте отчёт заново","Preview expired; prepare the report again"),Toast.LENGTH_LONG).show();return;}
            final Uri target=data.getData();
            new Thread(()->{
                boolean ok=false;
                synchronized(DEVELOPER_REPORT_EXPORT_LOCK){
                    if(generation==DEVELOPER_REPORT_GENERATION.get()){
                        try(OutputStream output=getContentResolver().openOutputStream(target,"w")){
                            if(output!=null){output.write(report.getBytes(StandardCharsets.UTF_8));ok=true;}
                        }catch(IOException|RuntimeException ignored){}
                    }
                }
                final boolean saved=ok;runOnUiThread(()->{if(!isDestroyed())Toast.makeText(this,saved?lr("Отчёт сохранён","Report saved"):lr("Не удалось сохранить отчёт","Could not save report"),Toast.LENGTH_LONG).show();});
            }).start();return;
        }
        if(requestCode!=DiagnosticLog.EXPORT_REQUEST||resultCode!=RESULT_OK||data==null||data.getData()==null)return;
        final Uri target=data.getData();
        final long since=diagnosticSince;
        new Thread(()->{
            boolean ok=false;
            try(OutputStream output=getContentResolver().openOutputStream(target,"w")){
                if(output!=null){DiagnosticLog.export(getFilesDir(),output,since);ok=true;}
            }catch(IOException|RuntimeException ignored){}
            final boolean saved=ok;
            runOnUiThread(()->{if(!isDestroyed())Toast.makeText(this,saved?"Логи сохранены":"Не удалось сохранить логи",Toast.LENGTH_LONG).show();});
        }).start();
    }
    private void buildMemoryPanel(LinearLayout parent){
        LinearLayout card=section(parent,"Память Евы",7);
        CheckBox use=new CheckBox(this);
        use.setText("Автоматически запоминать и использовать память");
        use.setTextColor(TEXT);use.setTextSize(14);
        use.setChecked(automaticMemoryEnabled());
        use.setOnCheckedChangeListener((button,checked)->getPreferences(0).edit().putBoolean("automatic_memory_enabled",checked).apply());
        card.addView(use);
        card.addView(label("Ева запоминает явно выраженные постоянные предпочтения. Здесь можно просмотреть и удалить заметки. Память может передаваться выбранному провайдеру, но не публичному поиску. Не сохраняйте секреты.",12,MUTED));
        memoryInput=new EditText(this);memoryInput.setHint("Что запомнить?");
        memoryInput.setMaxLines(5);memoryInput.setSaveEnabled(false);
        memoryInput.setInputType(android.text.InputType.TYPE_CLASS_TEXT|android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE);
        card.addView(memoryInput);
        LinearLayout controls=new LinearLayout(this);
        memoryAdd=action("Запомнить");memoryRefresh=iconAction("↻","Обновить память");
        controls.addView(memoryAdd,new LinearLayout.LayoutParams(0,dp(TOUCH_SIZE),1));
        LinearLayout.LayoutParams refreshParams=new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE));refreshParams.leftMargin=dp(SMALL_SPACE);
        controls.addView(memoryRefresh,refreshParams);card.addView(controls);
        memoryStatus=label("",12,MUTED);memoryStatus.setVisibility(View.GONE);card.addView(memoryStatus);
        memoryRows=vertical();card.addView(memoryRows);
        memoryRefresh.setOnClickListener(v->refreshMemory());
        memoryAdd.setOnClickListener(v->{
            String content=memoryInput.getText().toString().trim();
            if(content.isEmpty()||content.getBytes(StandardCharsets.UTF_8).length>2000){memoryInput.setError("От 1 до 2000 байт текста");return;}
            runMemoryRequest("saveMemory","android-memory-"+java.util.UUID.randomUUID(),content,true);
        });
        styleSection(card);stylePrimaryButton(memoryAdd);foldSection(card,false);
    }
    private boolean automaticMemoryEnabled(){return getPreferences(0).getBoolean("automatic_memory_enabled",true);}
    private void refreshMemory(){runMemoryRequest("listMemory","","",false);}
    private void setMemoryBusy(boolean value){
        memoryBusy=value;memoryInput.setEnabled(!value);memoryAdd.setEnabled(!value);memoryRefresh.setEnabled(!value);
        for(int i=0;i<memoryRows.getChildCount();i++){
            View child=memoryRows.getChildAt(i);
            if(child instanceof LinearLayout){View remove=((LinearLayout)child).getChildAt(1);if(remove!=null)remove.setEnabled(!value);}
        }
    }
    private void memoryMessage(String text){memoryStatus.setText(text);memoryStatus.setVisibility(text.isEmpty()?View.GONE:View.VISIBLE);}
    private void runMemoryRequest(String action,String id,String content,boolean clearInput){
        if(memoryBusy||memoryInput==null||isDestroyed()||isFinishing())return;
        setMemoryBusy(true);memoryMessage("Загрузка…");
        new Thread(()->{
            String reply;
            try{reply=NativeBridge.moduleRequest(getFilesDir().getAbsolutePath(),action,id,content);}
            catch(LinkageError|RuntimeException e){reply=null;}
            DiagnosticLog.record(reply!=null&&reply.startsWith("OK\n")?DiagnosticLog.Event.MEMORY_OK:DiagnosticLog.Event.MEMORY_ERROR,0);
            final String response=reply;
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing())return;
                setMemoryBusy(false);
                if(response==null||!response.startsWith("OK\n")){
                    memoryMessage(response!=null&&response.startsWith("ERR\n")?response.substring(4):"Память недоступна");
                    return;
                }
                if("listMemory".equals(action)){
                    try{renderMemory(new JSONArray(response.substring(3)));memoryLoaded=true;memoryMessage("");}
                    catch(JSONException e){memoryLoaded=false;memoryMessage("Не удалось прочитать заметки");}
                }else{
                    if(clearInput)memoryInput.setText("");
                    memoryLoaded=false;refreshMemory();
                }
            });
        }).start();
    }
    private void renderMemory(JSONArray notes) throws JSONException {
        memoryRows.removeAllViews();
        if(notes.length()==0){memoryRows.addView(label("Нет сохранённых заметок",13,MUTED));return;}
        for(int i=0;i<notes.length();i++){
            JSONObject note=notes.getJSONObject(i);
            String id=note.getString("id"),body=note.getString("content");
            LinearLayout row=new LinearLayout(this);row.setGravity(android.view.Gravity.CENTER_VERTICAL);
            row.setPadding(dp(SPACE),dp(SPACE),dp(SMALL_SPACE),dp(SPACE));row.setBackground(rounded(0x551b2940,0x30435676,ROW_RADIUS));
            TextView value=label(body,14,TEXT);value.setTextIsSelectable(true);
            row.addView(value,new LinearLayout.LayoutParams(0,-2,1));
            Button remove=iconAction("×","Удалить заметку");
            row.addView(remove,new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE)));
            remove.setOnClickListener(v->{if(memoryBusy)return;new EvaDialogBuilder().setTitle("Удалить заметку?").setDangerousPositive()
                .setMessage("Она больше не будет использоваться в новых запросах.")
                .setNegativeButton("Отмена",null).setPositiveButton("Удалить",(dialog,which)->runMemoryRequest("forgetMemory",id,"",false)).show();});
            LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(SMALL_SPACE);memoryRows.addView(row,lp);
        }
    }

    private void buildDeviceHubPanel(LinearLayout parent){
        LinearLayout card=section(parent,"Устройства",3);
        card.addView(label("Безопасный локальный реестр устройств Евы. Адрес или название не дают полномочий: до подтверждённого сопряжения команды не отправляются.",12,MUTED));
        LinearLayout controls=new LinearLayout(this);
        deviceAdd=action("Добавить устройство");
        deviceRefresh=iconAction("↻","Обновить список устройств");
        controls.addView(deviceAdd,new LinearLayout.LayoutParams(0,dp(TOUCH_SIZE),1));
        LinearLayout.LayoutParams refreshLp=new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE));
        refreshLp.leftMargin=dp(SMALL_SPACE);
        controls.addView(deviceRefresh,refreshLp);
        card.addView(controls);
        deviceStop=action("Аварийная остановка команд");
        LinearLayout.LayoutParams stopLp=new LinearLayout.LayoutParams(-1,-2);
        stopLp.topMargin=dp(SMALL_SPACE);
        card.addView(deviceStop,stopLp);
        deviceStatus=label("",12,MUTED);
        deviceStatus.setVisibility(View.GONE);
        card.addView(deviceStatus);
        deviceRows=vertical();
        card.addView(deviceRows);
        deviceAdd.setOnClickListener(v->showAddDeviceDialog());
        deviceRefresh.setOnClickListener(v->refreshDeviceHub());
        deviceStop.setOnClickListener(v->toggleDeviceEmergencyStop());
        styleSection(card);
        stylePrimaryButton(deviceAdd);
        foldSection(card,false,()->DeviceHubPresentation.sectionSummary(deviceSnapshot),refresh->deviceSummaryRefresh=refresh);
    }

    private void refreshDeviceHub(){runDeviceHubRequest("listDevices","","");}

    private void setDeviceHubBusy(boolean value){
        deviceBusy=value;
        if(deviceAdd!=null)deviceAdd.setEnabled(!value);
        if(deviceRefresh!=null)deviceRefresh.setEnabled(!value);
        if(deviceStop!=null)deviceStop.setEnabled(!value);
    }

    private void deviceHubMessage(String text){
        if(deviceStatus==null)return;
        deviceStatus.setText(text);
        deviceStatus.setVisibility(text.isEmpty()?View.GONE:View.VISIBLE);
    }

    private void runDeviceHubRequest(String action,String id,String content){
        if(deviceBusy||deviceRows==null||isDestroyed()||isFinishing())return;
        setDeviceHubBusy(true);
        deviceHubMessage("Обновление реестра устройств…");
        new Thread(()->{
            String reply;
            try{reply=NativeBridge.moduleRequest(getFilesDir().getAbsolutePath(),action,id,content);}
            catch(LinkageError|RuntimeException e){reply=null;}
            final String response=reply;
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing())return;
                setDeviceHubBusy(false);
                if(response==null||!response.startsWith("OK\n")){
                    deviceHubMessage(response!=null&&response.startsWith("ERR\n")?response.substring(4):"Реестр устройств недоступен");
                    return;
                }
                try{
                    deviceSnapshot=DeviceHubPresentation.parseSnapshot(response.substring(3));
                    deviceLoaded=true;
                    deviceHubMessage("");
                    renderDeviceHub(deviceSnapshot);
                    if(deviceSummaryRefresh!=null)deviceSummaryRefresh.run();
                }catch(JSONException e){
                    deviceLoaded=false;
                    deviceHubMessage("Не удалось прочитать список устройств");
                }
            });
        }).start();
    }

    private void renderDeviceHub(DeviceHubPresentation.Snapshot snapshot){
        deviceRows.removeAllViews();
        if(deviceStop!=null){
            deviceStop.setText(snapshot.emergencyStop?"Снять аварийную остановку":"Аварийная остановка команд");
            if(snapshot.emergencyStop)styleDangerButton(deviceStop);
            else stylePrimaryButton(deviceStop);
        }
        if(snapshot.emergencyStop){
            deviceRows.addView(label("Аварийная остановка включена: отправка любых команд устройствам заблокирована.",12,0xffffb4a9));
        }
        if(snapshot.devices.isEmpty()){
            deviceRows.addView(label("Нет добавленных устройств. Нажмите «Добавить устройство», чтобы зарегистрировать устройство локально.",13,MUTED));
            return;
        }
        for(DeviceHubPresentation.DeviceItem item:snapshot.devices){
            LinearLayout card=vertical();
            card.setPadding(dp(SPACE),dp(SPACE),dp(SPACE),dp(SPACE));
            card.setBackground(rounded(0x551b2940,0x30435676,ROW_RADIUS));
            TextView title=label(item.displayName,15,TEXT);
            card.addView(title);
            card.addView(label(DeviceHubPresentation.transportLabel(item.transport)+" · "+item.endpoint,12,MUTED));
            card.addView(label("Подключение: "+DeviceHubPresentation.connectionLabel(item.connectionState),12,0xffcfe2f7));
            int trustColor="trusted".equals(item.trustState)?0xff80dfb4:("revoked".equals(item.trustState)?0xffffb4a9:0xffffd394);
            card.addView(label("Доверие: "+DeviceHubPresentation.trustLabel(item.trustState),12,trustColor));
            card.addView(label(DeviceHubPresentation.accessSummary(item,snapshot.emergencyStop),12,MUTED));
            LinearLayout actions=new LinearLayout(this);
            Button rename=action("Переименовать");
            actions.addView(rename,new LinearLayout.LayoutParams(0,-2,1));
            rename.setOnClickListener(v->showRenameDeviceDialog(item));
            if(!"revoked".equals(item.trustState)){
                Button revoke=action("Отозвать доступ");
                LinearLayout.LayoutParams revokeLp=new LinearLayout.LayoutParams(0,-2,1);
                revokeLp.leftMargin=dp(SMALL_SPACE);
                actions.addView(revoke,revokeLp);
                revoke.setOnClickListener(v->confirmRevokeDevice(item));
            }
            Button remove=iconAction("×","Удалить устройство");
            LinearLayout.LayoutParams removeLp=new LinearLayout.LayoutParams(dp(TOUCH_SIZE),dp(TOUCH_SIZE));
            removeLp.leftMargin=dp(SMALL_SPACE);
            actions.addView(remove,removeLp);
            remove.setOnClickListener(v->confirmRemoveDevice(item));
            LinearLayout.LayoutParams actionsLp=new LinearLayout.LayoutParams(-1,-2);
            actionsLp.topMargin=dp(SMALL_SPACE);
            card.addView(actions,actionsLp);
            LinearLayout.LayoutParams cardLp=new LinearLayout.LayoutParams(-1,-2);
            cardLp.topMargin=dp(SMALL_SPACE);
            deviceRows.addView(card,cardLp);
        }
    }

    private void showAddDeviceDialog(){
        if(deviceBusy)return;
        LinearLayout form=vertical();
        form.addView(label("Новое устройство добавляется без доверия и разрешений. До подтверждённого сопряжения команды не отправляются.",12,MUTED));
        EditText nameInput=new EditText(this);
        nameInput.setHint("Название (например, Домашний ПК)");
        nameInput.setSaveEnabled(false);
        form.addView(nameInput);
        Spinner transportSpinner=evaSpinner();
        transportSpinner.setAdapter(pickerAdapter(DeviceHubPresentation.TRANSPORT_LABELS));
        form.addView(transportSpinner);
        EditText endpointInput=new EditText(this);
        endpointInput.setHint("Адрес или ID (например, 192.168.1.20:7443)");
        endpointInput.setSaveEnabled(false);
        form.addView(endpointInput);
        EvaDialog dialog=new EvaDialogBuilder()
                .setTitle("Добавить устройство")
                .setView(form)
                .setNegativeButton("Отмена",null)
                .setPositiveButton("Добавить",null)
                .create();
        dialog.show();
        Button confirm=dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE);
        if(confirm!=null){
            confirm.setOnClickListener(v->{
                String name=nameInput.getText().toString();
                String endpoint=endpointInput.getText().toString();
                String nameErr=DeviceHubPresentation.validateName(name);
                if(!nameErr.isEmpty()){nameInput.setError(nameErr);return;}
                String endpointErr=DeviceHubPresentation.validateEndpoint(endpoint);
                if(!endpointErr.isEmpty()){endpointInput.setError(endpointErr);return;}
                try{
                    String payload=DeviceHubPresentation.buildAddPayload(name,transportSpinner.getSelectedItemPosition(),endpoint);
                    dialog.dismiss();
                    runDeviceHubRequest("addDevice","",payload);
                }catch(JSONException e){
                    endpointInput.setError("Не удалось подготовить данные устройства");
                }
            });
        }
    }

    private void showRenameDeviceDialog(DeviceHubPresentation.DeviceItem item){
        if(deviceBusy)return;
        LinearLayout form=vertical();
        form.addView(label("Переименование меняет только отображаемое имя и не изменяет статус доверия или разрешения.",12,MUTED));
        EditText nameInput=new EditText(this);
        nameInput.setText(item.displayName);
        nameInput.setHint("Новое название");
        nameInput.setSaveEnabled(false);
        form.addView(nameInput);
        EvaDialog dialog=new EvaDialogBuilder()
                .setTitle("Переименовать устройство")
                .setView(form)
                .setNegativeButton("Отмена",null)
                .setPositiveButton("Сохранить",null)
                .create();
        dialog.show();
        Button confirm=dialog.getButton(android.content.DialogInterface.BUTTON_POSITIVE);
        if(confirm!=null){
            confirm.setOnClickListener(v->{
                String nextName=nameInput.getText().toString();
                String err=DeviceHubPresentation.validateName(nextName);
                if(!err.isEmpty()){nameInput.setError(err);return;}
                dialog.dismiss();
                runDeviceHubRequest("renameDevice",item.deviceId,nextName.trim());
            });
        }
    }

    private void confirmRevokeDevice(DeviceHubPresentation.DeviceItem item){
        if(deviceBusy)return;
        new EvaDialogBuilder()
                .setTitle("Отозвать доступ?")
                .setDangerousPositive()
                .setMessage("Все разрешения для «"+item.displayName+"» будут немедленно отозваны, подключение разорвано, а команды заблокированы до нового сопряжения.")
                .setNegativeButton("Отмена",null)
                .setPositiveButton("Отозвать",(dialog,which)->runDeviceHubRequest("revokeDevice",item.deviceId,""))
                .show();
    }

    private void confirmRemoveDevice(DeviceHubPresentation.DeviceItem item){
        if(deviceBusy)return;
        new EvaDialogBuilder()
                .setTitle("Удалить устройство?")
                .setDangerousPositive()
                .setMessage("Устройство «"+item.displayName+"» и все его разрешения будут удалены из реестра. Запись об удалении сохранится в журнале аудита.")
                .setNegativeButton("Отмена",null)
                .setPositiveButton("Удалить",(dialog,which)->runDeviceHubRequest("removeDevice",item.deviceId,""))
                .show();
    }

    private void toggleDeviceEmergencyStop(){
        if(deviceBusy)return;
        boolean currentlyStopped=deviceSnapshot!=null&&deviceSnapshot.emergencyStop;
        if(currentlyStopped){
            runDeviceHubRequest("setDeviceEmergencyStop","","off");
            return;
        }
        new EvaDialogBuilder()
                .setTitle("Включить аварийную остановку?")
                .setDangerousPositive()
                .setMessage("Все команды ко всем устройствам будут немедленно заблокированы до ручного снятия остановки. Настройка сохраняется после перезапуска.")
                .setNegativeButton("Отмена",null)
                .setPositiveButton("Остановить",(dialog,which)->runDeviceHubRequest("setDeviceEmergencyStop","","on"))
                .show();
    }

    private AndroidUpdate readUpdateMetadata() throws Exception {
        return AndroidReleaseDiscovery.discover(AndroidReleaseDiscovery::fetch,AndroidReleaseDiscovery.diagnostics());
    }
    private android.content.SharedPreferences updatePrefs(){return getSharedPreferences("android_updates",MODE_PRIVATE);}
    private void showDeveloperMenu(){
        if(developerDialog!=null&&developerDialog.isShowing())return;
        android.view.ViewParent parent=developerContent.getParent();
        if(parent instanceof android.view.ViewGroup)((android.view.ViewGroup)parent).removeView(developerContent);
        EvaDialog dialog=new EvaDialogBuilder().setTitle("Диагностика")
            .setView(developerContent).setPositiveButton("Закрыть",null).create();
        developerDialog=dialog;
        dialog.setOnDismissListener(ignored->{
            android.view.ViewParent owner=developerContent.getParent();
            if(owner instanceof android.view.ViewGroup)((android.view.ViewGroup)owner).removeView(developerContent);
            if(developerDialog==dialog)developerDialog=null;
        });
        dialog.show();
    }
    private void showUpdateHistory(){
        LinearLayout rows=vertical();
        TextView hint=label("Версии, установленные на этом устройстве",12,MUTED);rows.addView(hint);
        String exported=updatePrefs().getString("last_export","");
        if(!exported.isEmpty())rows.addView(label("Последний сохранённый APK · "+exported,12,MUTED));
        String changelog="";
        try(java.io.InputStream in=getAssets().open("release-notes.md")){
            java.io.ByteArrayOutputStream bytes=new java.io.ByteArrayOutputStream();
            byte[] buffer=new byte[4096];int n;
            while((n=in.read(buffer))!=-1)bytes.write(buffer,0,n);
            changelog=bytes.toString("UTF-8");
        }catch(IOException ignored){}
        for(String installed:UpdatePresentation.historyVersions(updatePrefs().getString("history",""),BuildConfig.VERSION_NAME)){
            LinearLayout tile=vertical();tile.setBackground(compactGlass());tile.setPadding(dp(12),dp(10),dp(12),dp(10));
            LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);lp.topMargin=dp(8);rows.addView(tile,lp);
            boolean current=installed.equals(BuildConfig.VERSION_NAME);
            TextView title=heading(installed+(current?" · Текущая версия":""),16);
            title.setTextColor(current?0xff80dfb4:TEXT);tile.addView(title);
            long at=updatePrefs().getLong("installed_at_"+installed,0);
            if(at>0){java.util.Date date=new java.util.Date(at);
                tile.addView(label("Зафиксирована: "+android.text.format.DateFormat.getDateFormat(this).format(date)+" · "+android.text.format.DateFormat.getTimeFormat(this).format(date),12,MUTED));}
            String changes=UpdatePresentation.notes(changelog,installed);
            TextView detail=label(changes.isEmpty()?"Описание изменений недоступно":changes,13,0xffc7d6eb);
            detail.setPadding(0,dp(6),0,0);detail.setLineSpacing(dp(2),1.08f);tile.addView(detail);
        }
        new EvaDialogBuilder().setTitle("История обновлений").setView(rows).setPositiveButton("Закрыть",null).show();
    }
    private void recordInstalledVersion(){
        String old=updatePrefs().getString("installed","");
        if(!BuildConfig.VERSION_NAME.equals(old)){
            String history=updatePrefs().getString("history","");
            updatePrefs().edit().putString("installed",BuildConfig.VERSION_NAME).putString("history",String.join("\n",UpdatePresentation.historyVersions(history,BuildConfig.VERSION_NAME)))
                .putLong("installed_at_"+BuildConfig.VERSION_NAME,System.currentTimeMillis()).apply();
            android.app.NotificationManager nm=getSystemService(android.app.NotificationManager.class);if(nm!=null)nm.cancel("eva_update",2);
        }
    }
    private void consumeUpdateIntent(Intent intent){
        if(intent!=null&&UPDATE_NOTICE.equals(intent.getAction())){intent.setAction(Intent.ACTION_MAIN);openUpdates();}
    }
    private void openUpdates(){
        if(ui.githubReview){Toast.makeText(this,"Сначала завершите подтверждение в чате",Toast.LENGTH_SHORT).show();return;}
        selectPage(4);updateBody.setVisibility(View.VISIBLE);renderUpdate();
        updateTitle.post(()->{if(!isDestroyed()){android.graphics.Rect rect=new android.graphics.Rect(0,0,updateTitle.getWidth(),updateTitle.getHeight());updateTitle.requestRectangleOnScreen(rect,false);}});
        if(!busy&&asset==null)checkUpdates(false);
    }
    private void renderUpdate(){
        if(updateTitle==null||updateBody==null||download==null)return;
        boolean available=asset!=null;
        boolean current=UpdatePresentation.isCurrent(available,updateMessage);
        boolean error=updateMessage.startsWith("Не удалось");
        String suffix=UpdatePresentation.summary(BuildConfig.VERSION_NAME,available?asset.version:null,updateMessage);
        String titleText="Обновления"+suffix;
        setSectionChevron(updateTitle,updateBody.getVisibility()==View.VISIBLE);
        android.text.SpannableString colored=new android.text.SpannableString(titleText);
        if(current||available||error){
            int start=titleText.indexOf(" · ")+3;
            colored.setSpan(new android.text.style.ForegroundColorSpan(current?0xff80dfb4:error?0xffffba85:ACCENT),start,titleText.length(),android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        updateTitle.setText(colored);
        updateTitle.setContentDescription("Обновления"+suffix+(updateBody.getVisibility()==View.VISIBLE?", свернуть":", раскрыть"));
        status.setText(current?"✓  "+updateMessage:updateMessage);
        status.setTextColor(current?0xff80dfb4:error?0xffffba85:available?ACCENT:TEXT);
        updateVersions.setText(available?"Установлена: "+BuildConfig.VERSION_NAME+"   →   "+asset.version:"");
        updateVersions.setVisibility(available?View.VISIBLE:View.GONE);
        String checked=updateCheckedAt>0?"Последняя успешная проверка: "+android.text.format.DateFormat.getTimeFormat(this).format(new java.util.Date(updateCheckedAt)):"";
        String size=available?UpdatePresentation.size(asset.size):"";
        updateDetails.setText(size+(size.isEmpty()||checked.isEmpty()?"":"\n")+checked);
        updateDetails.setVisibility(updateDetails.length()==0?View.GONE:View.VISIBLE);
        updateNotes.setText(updateChangeLog.isEmpty()?"":"Что нового\n"+updateChangeLog);
        updateNotes.setVisibility(available&&!updateChangeLog.isEmpty()?View.VISIBLE:View.GONE);
        download.setText(verifiedUpdateFile!=null?"Установить обновление":"Обновить Еву");
        if(updateProgress!=null&&!updateMessage.startsWith("Загрузка APK"))updateProgress.setVisibility(View.GONE);
        download.setVisibility(available?View.VISIBLE:View.GONE);
        download.setEnabled(available&&!busy);
        check.setEnabled(!busy&&!updateInstalling&&!updatePermissionPending);
        if(updateBanner!=null){
            updateBanner.setVisibility(available&&!asset.version.equals(dismissedUpdate)?View.VISIBLE:View.GONE);
            if(available){
                updateBannerText.setText((busy?updateMessage:"Доступно обновление")+"\n"+asset.version);
                updateBannerAction.setText(verifiedUpdateFile!=null?"Установить":"Обновить");
                updateBannerAction.setEnabled(!busy&&!updateInstalling&&!updatePermissionPending);
            }
        }
        if(tabs.size()>4&&tabs.get(4)!=null){
            tabs.get(4).setText(available?"Настройки •":"Настройки");
            tabs.get(4).setContentDescription(available?"Настройки, доступно обновление":"Настройки");
        }
    }
    private void pollUpdates(){
        updateHandler.removeCallbacks(updateTick);
        if(!updateForeground||isDestroyed()||isFinishing())return;
        int session=updatePrefs().getInt(UpdateInstallState.SESSION_KEY,-1);
        if(session>=0){
            int result=updatePrefs().getInt("install_result",Integer.MIN_VALUE);
            if(UpdateInstallState.isTerminal(result)){
                updatePrefs().edit().remove(UpdateInstallState.SESSION_KEY).remove("install_result").apply();
                updateInstalling=false;busy=false;updateMessage=UpdateInstallState.resultMessage(result);
                if(result==android.content.pm.PackageInstaller.STATUS_SUCCESS){verifiedUpdateFile=null;verifiedMetadata=null;}
                renderUpdate();
            }else{
                updateInstalling=true;
                try{
                    if(getPackageManager().getPackageInstaller().getSessionInfo(session)==null){
                        updatePrefs().edit().remove(UpdateInstallState.SESSION_KEY).remove("install_result").apply();
                        updateInstalling=false;updateMessage="Установка прервана. Повторите попытку.";renderUpdate();
                    }
                }catch(RuntimeException ignored){}
            }
        }
        if(!busy&&!updateInstalling&&!updatePermissionPending&&android.os.SystemClock.elapsedRealtime()>=nextUpdateCheck)checkUpdates(false);
        updateHandler.postDelayed(updateTick,updateInstalling?1000:30000);
    }
    private void notifyUpdate(AndroidUpdate candidate){
        android.app.NotificationManager nm=getSystemService(android.app.NotificationManager.class);
        String key="notified";
        if(nm==null||!nm.areNotificationsEnabled()||candidate.version.equals(updatePrefs().getString(key,"")))return;
        if(android.os.Build.VERSION.SDK_INT>=33&&checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS)!=android.content.pm.PackageManager.PERMISSION_GRANTED)return;
        try{
            android.app.NotificationChannel channel=new android.app.NotificationChannel("eva_updates","Обновления Евы",android.app.NotificationManager.IMPORTANCE_LOW);
            nm.createNotificationChannel(channel);
            Intent intent=new Intent(this,MainActivity.class).setAction(UPDATE_NOTICE).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP|Intent.FLAG_ACTIVITY_SINGLE_TOP);
            android.app.PendingIntent pending=android.app.PendingIntent.getActivity(this,7342,intent,android.app.PendingIntent.FLAG_UPDATE_CURRENT|android.app.PendingIntent.FLAG_IMMUTABLE);
            nm.notify("eva_update",2,new android.app.Notification.Builder(this,"eva_updates").setSmallIcon(R.drawable.ic_eva_notification)
                .setContentTitle("Доступно обновление Евы").setContentText("Версия "+candidate.version).setAutoCancel(true).setOnlyAlertOnce(true).setContentIntent(pending).build());
            updatePrefs().edit().putString(key,candidate.version).apply();
        }catch(RuntimeException ignored){}
    }
    private String readUpdateNotes(AndroidUpdate metadata){
        try{return UpdatePresentation.notes(readText("https://raw.githubusercontent.com/rkfsociety/EvoHime/main/android/release-notes.md",false),metadata.version);}
        catch(Exception ignored){return "";}
    }
    private AndroidUpdateChecks.Payload loadUpdateSnapshot() throws Exception {
        DiagnosticLog.record(DiagnosticLog.Event.UPDATE_CHECK,0);
        try{
            AndroidUpdate metadata=readUpdateMetadata();
            String notes=metadata.isNewerThan(BuildConfig.VERSION_NAME)?readUpdateNotes(metadata):"";
            return new AndroidUpdateChecks.Payload(metadata,notes);
        }catch(Exception e){
            DiagnosticLog.recordException(e);DiagnosticLog.record(DiagnosticLog.Event.UPDATE_CHECK_ERROR,0);
            throw e;
        }
    }
    private void checkUpdates(){checkUpdates(true);}
    private void checkUpdates(boolean manual) {
        if(busy||updateInstalling||updatePermissionPending)return;
        busy=true;updateMessage="Проверка обновлений…";renderUpdate();
        new Thread(()->{
            AndroidUpdateChecks.Snapshot snapshot=UPDATE_CHECKS.check(manual,
                android.os.SystemClock::elapsedRealtime,System::currentTimeMillis,this::loadUpdateSnapshot);
            runOnUiThread(()->{
                if(isFinishing()||isDestroyed())return;
                busy=false;nextUpdateCheck=snapshot.nextAutomaticAt;
                if(snapshot.successful()){
                    AndroidUpdate metadata=snapshot.payload.metadata;
                    asset=metadata.isNewerThan(BuildConfig.VERSION_NAME)?metadata:null;
                    updateMessage=asset==null?"Установлена последняя версия":"Доступно обновление";
                    updateChangeLog=snapshot.payload.notes;
                    // Reopening the settings or recreating Activity must not fabricate a new successful check.
                    updateCheckedAt=snapshot.checkedAtMillis;
                    if(asset==null){android.app.NotificationManager nm=getSystemService(android.app.NotificationManager.class);if(nm!=null)nm.cancel("eva_update",2);}
                    else notifyUpdate(asset);
                }else updateMessage="Не удалось проверить обновления. Повторите попытку чуть позже.";
                renderUpdate();
            });
        },"eva-release-check").start();
    }
    private boolean updateWorkActive(){return anyChatWork()||githubAccountBusy||!deletingChats.isEmpty();}
    private void updatePrimaryAction(){
        if(busy||updateInstalling||updatePermissionPending)return;
        if(verifiedUpdateFile!=null&&verifiedMetadata!=null&&asset!=null&&asset.version.equals(verifiedMetadata.version)){
            installVerifiedUpdate();return;
        }
        if(asset==null){checkUpdates();return;}
        if(verifiedUpdateFile!=null){verifiedUpdateFile.delete();verifiedUpdateFile=null;verifiedMetadata=null;}
        final AndroidUpdate candidate=asset;
        busy=true;updateMessage="Загрузка APK… 0%";updateProgress.setProgress(0);updateProgress.setVisibility(View.VISIBLE);renderUpdate();
        EvaBackgroundService.execute(getApplicationContext(),()->{
            File file=null;
            try{
                VerifiedAndroidUpdate.readProvenance(candidate);
                final int[] last={0};
                file=VerifiedAndroidUpdate.download(getApplicationContext(),candidate,bytes->{
                    int percent=(int)(bytes*100/candidate.size);
                    if(percent!=last[0]){
                        last[0]=percent;
                        runOnUiThread(()->{if(!isDestroyed()){updateProgress.setProgress(percent);updateMessage="Загрузка APK… "+percent+"%";renderUpdate();}});
                    }
                });
            }catch(Exception failure){DiagnosticLog.recordException(failure);DiagnosticLog.record(DiagnosticLog.Event.APK_ERROR,DiagnosticLog.apkError(failure));}
            final File result=file;
            if(result!=null)DiagnosticLog.record(DiagnosticLog.Event.APK_VERIFIED,1);
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing()){if(result!=null)result.delete();return;}
                busy=false;
                if(result==null){updateMessage="Не удалось загрузить или проверить APK. Повторите попытку.";renderUpdate();return;}
                verifiedUpdateFile=result;verifiedMetadata=candidate;
                updateMessage="Обновление готово к установке";renderUpdate();
                if(updateForeground&&!updateWorkActive())installVerifiedUpdate();
            });
        });
    }
    private void installVerifiedUpdate(){
        if(verifiedUpdateFile==null||verifiedMetadata==null||busy||updateInstalling)return;
        if(updateWorkActive()){updateMessage="Завершите текущую работу перед установкой.";renderUpdate();return;}
        if(!getPackageManager().canRequestPackageInstalls()){
            updatePermissionPending=true;updateMessage="Разрешите установку из EvoHime в настройках Android.";renderUpdate();
            try{startActivityForResult(new Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,Uri.parse("package:"+getPackageName())),UPDATE_PERMISSION_REQUEST);}
            catch(RuntimeException failure){updatePermissionPending=false;updateMessage="Не удалось открыть разрешения Android.";renderUpdate();}
            return;
        }
        final File file=verifiedUpdateFile;
        final AndroidUpdate metadata=verifiedMetadata;
        busy=true;updateInstalling=true;updateMessage="Подготовка установки…";renderUpdate();
        new Thread(()->{
            android.content.pm.PackageInstaller installer=getPackageManager().getPackageInstaller();
            int id=-1;
            try{
                VerifiedAndroidUpdate.verifyForInstall(getApplicationContext(),file,metadata);
                android.content.pm.PackageInstaller.SessionParams params=new android.content.pm.PackageInstaller.SessionParams(android.content.pm.PackageInstaller.SessionParams.MODE_FULL_INSTALL);
                params.setAppPackageName(getPackageName());params.setSize(file.length());
                if(android.os.Build.VERSION.SDK_INT>=31)params.setRequireUserAction(android.content.pm.PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
                id=installer.createSession(params);
                try(android.content.pm.PackageInstaller.Session session=installer.openSession(id);InputStream in=new FileInputStream(file)){
                    try(OutputStream out=session.openWrite("base.apk",0,file.length())){
                        byte[] buffer=new byte[65536];int n;while((n=in.read(buffer))!=-1)out.write(buffer,0,n);
                        session.fsync(out);
                    }
                }
                final int sessionId=id;
                runOnUiThread(()->{
                    if(isDestroyed()||!updateForeground||updateWorkActive()){
                        try{installer.abandonSession(sessionId);}catch(RuntimeException ignored){}
                        busy=false;updateInstalling=false;updateMessage="Обновление готово к установке.";renderUpdate();return;
                    }
                    try(android.content.pm.PackageInstaller.Session session=installer.openSession(sessionId)){
                        Intent callback=new Intent(this,InstallResultReceiver.class).putExtra(UpdateInstallState.CALLBACK_SESSION,sessionId);
                        android.app.PendingIntent pending=android.app.PendingIntent.getBroadcast(this,sessionId,callback,
                            android.app.PendingIntent.FLAG_UPDATE_CURRENT|(android.os.Build.VERSION.SDK_INT>=31?android.app.PendingIntent.FLAG_MUTABLE:0));
                        if(!updatePrefs().edit().putInt(UpdateInstallState.SESSION_KEY,sessionId).putString("install_file",file.getName()).remove("install_result").commit())
                            throw new IOException("Не удалось сохранить состояние установки");
                        session.commit(pending.getIntentSender());busy=false;updateMessage="Подтвердите установку Android.";renderUpdate();
                        updateHandler.removeCallbacks(updateTick);updateHandler.postDelayed(updateTick,1000);
                    }catch(Exception failure){
                        try{installer.abandonSession(sessionId);}catch(RuntimeException ignored){}
                        updatePrefs().edit().remove(UpdateInstallState.SESSION_KEY).remove("install_result").apply();
                        busy=false;updateInstalling=false;updateMessage="Не удалось начать установку. Повторите попытку.";renderUpdate();
                    }
                });
            }catch(Exception failure){
                if(id>=0)try{installer.abandonSession(id);}catch(RuntimeException ignored){}
                DiagnosticLog.recordException(failure);
                runOnUiThread(()->{if(isDestroyed())return;busy=false;updateInstalling=false;
                    file.delete();verifiedUpdateFile=null;verifiedMetadata=null;updateMessage="Не удалось подготовить APK к установке.";renderUpdate();});
            }
        }).start();
    }
    private HttpURLConnection updateConnection(String address,boolean api,boolean binary) throws IOException {
        HttpURLConnection conn=(HttpURLConnection)new URL(address).openConnection();
        conn.setConnectTimeout(binary?20000:12000);conn.setReadTimeout(binary?30000:15000);
        conn.setUseCaches(false);
        conn.setInstanceFollowRedirects(false);
        conn.setRequestProperty("Cache-Control","no-cache, no-store, max-age=0");
        conn.setRequestProperty("Pragma","no-cache");
        conn.setRequestProperty("User-Agent","EvoHime-Android/"+BuildConfig.VERSION_NAME);
        conn.setRequestProperty("Accept",binary?"application/octet-stream":api?"application/vnd.github+json":"application/json");
        if(api)conn.setRequestProperty("X-GitHub-Api-Version","2022-11-28");
        if(binary)conn.setRequestProperty("Accept-Encoding","identity");
        return conn;
    }
    private String readText(String address,boolean api) throws Exception {
        IOException last=null;
        for(int attempt=0;attempt<3;attempt++){
            HttpURLConnection conn=updateConnection(AndroidUpdate.freshUrl(address,System.nanoTime()),api,false);
            try{
                int code=conn.getResponseCode();
                if(code!=200)throw new IOException("HTTP "+code+" ("+new URL(address).getHost()+")");
                try(InputStream in=conn.getInputStream();ByteArrayOutputStream out=new ByteArrayOutputStream()){
                    byte[] buf=new byte[8192];int n;
                    while((n=in.read(buf))!=-1){if(out.size()+n>16000000)throw new IOException("Response too large");out.write(buf,0,n);}
                    return out.toString(StandardCharsets.UTF_8.name());
                }
            }catch(IOException e){last=e;if(e.getMessage()!=null&&e.getMessage().matches("HTTP (401|403|404).*"))break;}
            finally{conn.disconnect();}
            if(attempt<2)Thread.sleep(1000L*(attempt+1));
        }
        throw last==null?new IOException("Network error"):last;
    }
}
