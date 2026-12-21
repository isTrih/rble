// Bun generates the checked-in OpenAPI document; no generator ships with the service.
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { strict as assert } from "node:assert";

type Schema = Record<string,unknown>;
const ref = (name: string) => ({ $ref: "#/components/schemas/"+name });
const text = (maxLength?:number, minLength?:number) => ({type:"string",minLength,maxLength});
const enumeration = (...values:string[]) => ({type:"string",enum:values});
const integer = (minimum=0,maximum=Number.MAX_SAFE_INTEGER) => ({type:"integer",minimum,maximum});
const id = integer(1), stamp = {...integer(), description:"Unix time in seconds (UTC)"};
const optional = (schema:Schema) => ({anyOf:[schema,{type:"null"}]});
const flag = {type:"boolean"};
const object = (properties:Schema, required=Object.keys(properties)) =>
  ({type:"object",additionalProperties:false,properties,required});
const list = (items:Schema,maxItems?:number,minItems?:number) => ({type:"array",items,minItems,maxItems});
const fields = (names:string) => names.split(" ");
const mask = {...text(19,1),pattern:"^[0-9]+$",description:"Unsigned decimal string. Unknown bits are rejected."};
const key = {...text(512,1),pattern:"^(?!.*(?:^|/)\\.{1,2}(?:/|$))[A-Za-z0-9._-]+(?:/[A-Za-z0-9._-]+)*$"};
const password = {...text(128,8),format:"password",writeOnly:true,description:"At most 128 UTF-16 code units. No control characters or whitespace-only passwords."};
const username = {...text(32,3),pattern:"^[a-zA-Z0-9_一-鿿][a-zA-Z0-9_.一-鿿-]{2,31}$"};
const code = {...text(128,8),pattern:"^[A-Za-z0-9_-]+$",writeOnly:true};
const token = {...text(43,43),pattern:"^[A-Za-z0-9_-]{43}$"};
const color = {...text(),pattern:"^#[0-9a-fA-F]{6}(?:[0-9a-fA-F]{2})?$"};
const num = (minimum:number,maximum:number)=>({type:"number",minimum,maximum});
const kind = enumeration("avatar","avatar_frame","badge","title","chat_bubble","profile_background","ui_background");
const meta = {type:"object",description:"UTF-8 JSON object, at most 4096 encoded bytes."};
const publicPlatform = enumeration("windows","macos","android","ios","watchos");
const device = {device_id:{...text(96),pattern:"^[A-Za-z0-9._-]*$"},platform:enumeration("windows","macos","android","ios","watchos","unknown"),app_version:text(48),icon_pack_version:integer(0,4294967295)};
const savedDevice={...device,platform:enumeration(...device.platform.enum,"web_admin")};
const equip = (priv:boolean) => {
  const item={id,asset_id:id,revision:id,...(priv?{grant_id:id,expires_at:optional(stamp)}:{})};
  return object(Object.fromEntries(kind.enum.map(k=>{
    const shown = k==="badge" || k==="title";
    const props = shown ? {...item,label:{...text(64,1),description:priv?"The same plain-text fallback shown on public member cards.":k==="title"?"Title text or the accessible name of an image-only title":"Badge name"}} : item;
    const title = k==="title" ? {color,background_color:color,image_only:{...flag,description:"Render only the artwork, preserving its aspect ratio. Do not paint the accessible label over it."},text_only:{...flag,description:"Render label locally. Do not request art for this asset_id."}} : {};
    return [k,list(object({...props,...title},Object.keys(priv?item:props)), shown?16:1)];
  })),[]);
};
const account = {id,username,nickname:text(48),level:integer(),xp:integer(),disabled:flag,createdAt:stamp,lastLoginAt:optional(stamp)};
const newLogin={username,password,device:ref("Device"),remember:flag};
const role={name:text(48,1),priority:{type:"integer",description:"Zero only for the existing built-in Member role. Custom roles start at 1.",minimum:0,maximum:999999},permissions:mask,metadata:meta};
const visual = {...optional(ref("AssetDescriptor")),description:"Titles can use art alone, text alone or a text overlay on artwork. Omit style.text for image-only titles."};
const cosmetics = {kind,name:text(64,1),description:text(512),asset:visual,style:ref("Style"),sort_order:integer(-2147483648,2147483647),active:flag};
const listUsers={users:list(ref("Account"),100),serverTime:stamp,presence:flag};
const invites={invites:list(ref("Invite"),100)}, audit={audit:list(ref("Audit"),100)};
const style = {
  text:optional(text(64,1)),color:optional(color),gradient:list(color,8),
  text_color:optional(color),background_color:optional(color),link_color:optional(color),
  insets:optional(list(integer(0,65535),4,4)),
  text_box:{description:"Optional one-glyph guide for chat_bubble only. x and y are top-left coordinates, size is the square side in original pixels. The square must fit the right-facing artwork. Saving it derives legacy padding. Font size stays local.",
    ...optional(object({x:integer(0,8191),y:integer(0,8191),size:integer(1,8192)}))},
  padding:optional(list(integer(0,1024),4,4)),
  corner:optional(ref("AssetDescriptor")),layers:list(ref("AssetDescriptor"),4),
  scale:optional(num(0.05,8)),offset:optional(list(num(-4096,4096),2,2)),
};
const instance={...text(32,32),pattern:"^[a-fA-F0-9]{32}$"};
const channelNumber=integer(0,4294967295);
const mode=enumeration("mixed","voice_only","forum");
const httpLink={...text(1024),pattern:"^https?://",format:"uri"};
const mediaPurpose=enumeration("avatar","cosmetic","image","video","icon","theme","release","patch");
const part=enumeration("primary","thumbnail","poster","animated");
const emoji={...text(64),description:"Empty or one supported emoji sequence."};
const draft={text:{...text(4000),description:"Up to 4000 characters, 8 KiB UTF-8 and 100 lines of Markdown. Headings render as bold lines. Lists, separators, emphasis, quotes, code and HTTP(S) links use existing text runs. Mention syntax is @{member:ID}, @{role:ID} or @{all}. No embedded HTML, images or scripts. Length, excessive structure and unsupported syntax return message_too_long, message_too_complex and unsupported_format respectively."},attachments:list(ref("Attachment"),4)};
const directory={layout:ref("Layout"),channels:list(object({id:channelNumber,instance,name:text(128),nickname:text(48),avatar:emoji,mode}))};
const listing=object({id:channelNumber,instance,name:text(128),nickname:text(48),avatar:emoji,mode:enumeration(...mode.enum,"direct")});
const digest={...text(64,64),pattern:"^[0-9a-f]{64}$"};
const track=enumeration("preview","beta","stable");
const artifact=object({file:text(200,1),size:integer(1,160*1048576),sha256:digest});
const releaseRevision={revision:id,actor:id,published_at:stamp,digest};
const verified={manifest:ref("SignedRelease"),signature:text(86,86),digest};
const configColor={...text(7,7),pattern:"^#[0-9a-fA-F]{6}$"};
const configAccount=integer(1000000000,1999999999);
const configId={...text(48,1),pattern:"^[a-zA-Z0-9_.-]+$"};
const configRules=list(ref("ConfigRule"),128);
const extensionEvent=enumeration("account.registered","profile.level_changed","cosmetics.granted","cosmetics.revoked",
  "cosmetics.expired","cosmetics.equipped","voice.joined","voice.left","voice.channel_changed","voice.duration_recorded",
  "message.sent","message.replied","message.edited","message.withdrawn","message.pinned","message.unpinned",
  "topic.created","topic.updated","file.added","file.removed","config.changed","release.changed");
const scopes=(plugin:boolean)=>object({
  channels:{...list(instance,32),uniqueItems:true,description:"Allowed immutable public channel instances only."},
  events:{...list(extensionEvent,32),uniqueItems:true},
  capabilities:{...list(enumeration("read_text","send_messages","send_cards",...(plugin?["profile","metadata","key_value","cosmetics","roles"]:[])),8),uniqueItems:true},
},[]);
const extension={id,name:text(32,1),sponsor:id,revision:id,created_at:stamp,last_used:optional(stamp),enabled:flag,expires_at:optional(stamp)};
const pluginInput={name:text(32,1),revision:integer(),manifest:ref("PluginManifest"),
  module:{...text(1398104,12),contentEncoding:"base64",contentMediaType:"application/wasm",writeOnly:true,
    description:"Up to 1 MiB raw. Standard Base64. Omit on replacement to reconfigure the installed module with the same digest."}};
const schemas:Record<string,Schema>={
  SignedRelease:object({schema:{const:3},channel:track,issued:stamp,expires:stamp,packages:list(object({
    platform:enumeration("windows-x64","macos-arm64","android-arm64"),version:text(64,5),build:integer(1,4294967295),
    full:artifact,deltas:list(object({format:{const:"zstd-prefix-v1"},from_build:id,base_size:integer(1048576,96*1048576),
    base_sha256:digest,patch:artifact,result:artifact}),4),
    policy:object({minimum_build:id,icon_pack_version:id,rollout_bps:integer(0,10000),starts_at:stamp})}),3,3)}),
  ReleaseCatalog:object({items:list(object({...releaseRevision,...verified}),3),history:list(object({...releaseRevision,channel:track}),30)}),
  ReleasePreview:object({expected_revision:integer(),changed:flag,...verified}),
  ReleaseTrack:object({channel:track}),
  ReleaseAnnouncement:object({channel:track,expected_revision:integer(),digest}),
  ExtensionOptions:object({channels:list(object({id:channelNumber,instance,name:text(128),mode,send:flag,moderate:flag})),events:list(extensionEvent,32)}),
  BotScope:scopes(false), PluginScope:scopes(true),
  BotCreate:object({name:text(32,1),scope:ref("BotScope"),valid_days:integer(1,365)}),
  BotRotate:object({revision:id,valid_days:integer(1,365)}),
  BotSecret:object({id,revision:id,expires_at:stamp,token:{...text(),format:"password",readOnly:true,description:"Displayed once. Never store in logs, URLs, screenshots or diagnostics."}}),
  BotList:object({items:list(object({...extension,scope:ref("BotScope")}),64)}),
  BotIdentity:object({id,revision:id,scope:ref("BotScope"),cursor:integer()}),
  BotEventPage:object({items:list(ref("Event"),32),cursor:integer(),more:flag}),
  BotMessage:object({channel:channelNumber,instance,topic:optional(id),message:object({
    nonce:{...text(64,16),pattern:"^[A-Za-z0-9_-]+$"},reply_to:optional(id),
    body:object({text:text(4000),card:optional(ref("Card"))},["text"])},["nonce","body"])},["channel","instance","message"]),
  PluginManifest:object({abi:{const:1},version:text(48,5),sha256:digest,scope:ref("PluginScope"),
    hooks:{...list(enumeration("before_message_send","check_custom_permission","resolve_client_config"),3),uniqueItems:true},
    roles:{...list(id,16),uniqueItems:true},cosmetics:{...list(id,64),uniqueItems:true},config:optional(meta)},fields("abi version sha256 scope")),
  PluginInstall:object({...pluginInput,revision:{const:0}}),
  PluginReplace:object({...pluginInput,revision:id},fields("name revision manifest")),
  PluginRevision:object({revision:id}),
  PluginChange:object({id,revision:id,enabled:flag}),
  PluginStatus:object({failures:integer(),tripped:flag,last_error:optional(text()),error_at:optional(stamp),
    calls:integer(),last_us:optional(integer()),last_fuel:optional(integer()),bytes:integer(8,1048576)}),
  PluginList:object({items:list(object({...extension,scope:ref("PluginScope"),manifest:ref("PluginManifest"),
    status:ref("PluginStatus"),errors:list(object({at:stamp,revision:id,code:text()}),16)}),12)}),
  ConfigVisual:object({static_key:key,animated_key:optional(key)},["static_key"]),
  ConfigSettings:{...object({
    colors:optional(object({accent:optional(configColor),tint:optional(configColor)},[])),
    font:optional(enumeration("system","rounded","mono")),
    welcome:optional(text(120)),
    background:optional(ref("ConfigVisual")),splash:optional(ref("ConfigVisual")),
    features:optional(object({animations:optional(flag),member_quality:optional(flag),welcome:optional(flag)},[])),
    shortcuts:optional({...list(enumeration("files","profile","sound","administration"),4),uniqueItems:true}),
    icon:optional(object({preset_icon_id:optional({...text(48,1),pattern:"^[a-z0-9_-]+$"}),
      min_icon_pack_version:optional(device.icon_pack_version),custom_icon_key:optional(key)},[]))
  },[]),description:"Presentation only. Omit to inherit, null to reset. Arrays, icon and each visual replace atomically. Only confirmed cosmetic or icon objects."},
  ConfigTarget:{oneOf:[
    object({kind:enumeration("global")}),
    object({kind:enumeration("level"),min:integer(0,4294967295),max:integer(0,4294967295)}),
    object({kind:enumeration("role"),role:id}),
    object({kind:enumeration("group"),members:{...list(configAccount,256,1),uniqueItems:true}}),
    object({kind:enumeration("platform"),platform:enumeration("windows","macos","android","ios"),version:optional({...text(96),description:"SemVer version requirement"})},["kind","platform"]),
    object({kind:enumeration("user"),account:configAccount}),
    object({kind:enumeration("device"),account:configAccount,device_id:{...device.device_id,minLength:1}})]},
  ConfigRule:{...object({id:configId,priority:integer(-32768,32767),target:ref("ConfigTarget"),
    rollout:{...integer(0,10000),default:10000,description:"Stable per-account basis points"},
    starts_at:optional(stamp),ends_at:optional(stamp),settings:ref("ConfigSettings")},fields("id target settings")),
    description:"Global, level, role/group, platform, account, then device. Higher priority and lexically later IDs apply last. End time is exclusive."},
  ConfigSnapshot:object({schema_version:{const:1},revision:integer(),next_change:optional(stamp),settings:ref("ConfigSettings"),
    icon_update_required:flag,resources:{type:"object",additionalProperties:ref("FileMeta"),maxProperties:5,
        description:"Only confirmed public files needed by this device. Compare digests against local cache before downloading."},checksum:{...digest,description:"SHA-256 of the UTF-8 compact, key-sorted JSON tuple [schema_version, revision, next_change, settings, icon_update_required, resources]."}}),
  ConfigDocument:object({revision:integer(),rules:configRules,history:list(object({revision:id,actor:configAccount,published_at:stamp,restored_from:optional(integer())}),30)}),
  ConfigDraft:object({expected_revision:integer(),rules:configRules}),
  ConfigRestore:object({expected_revision:integer(),revision:integer()}),
  ConfigPreview:object({account:configAccount,device_id:device.device_id,at:optional(stamp),rules:optional(configRules)},["account","device_id"]),
  ConfigResult:object({at:stamp,matched:list(configId,128),snapshot:ref("ConfigSnapshot")}),
  Folder:object({instance,channel:channelNumber,name:text(128),count:integer(),can_upload:flag}),
  ChannelFile:object({id,name:text(180,1),uploader:text(48),created_at:stamp,bytes:integer(1,268435456),sha256:digest,can_delete:flag}),
  FilePage:object({folders:list(ref("Folder")),current:optional(ref("Folder")),files:list(ref("ChannelFile"),64),before:optional(id)}),
  FileRequest:{...object({instance,name:text(180,1),primary:object({mime:enumeration("application/octet-stream"),bytes:integer(1,268435456),sha256:digest,
    width:integer(0,0),height:integer(0,0),duration_ms:integer(0,0)},fields("mime bytes sha256"))}),
    description:"Any format, no path components or reserved device names. Send metadata only. Confirm the upload before listing."},
  Reservation:{oneOf:[object({state:{const:"upload"},ticket:ref("UploadTicket")}),object({state:{const:"reused"},media:ref("Media")})]},
  Download:{...object({url:{type:"string",format:"uri"},range:text(),bytes:id,sha256:digest}),
    description:"Sensitive GET valid for 60 seconds. Send the exact signed Range, no redirects or account credentials. Require status 206 and verify total size and SHA-256. Never log the URL."},
  MediaUsage:object({enabled:flag,quota_bytes:{...integer(),description:"Zero means no personal quota when storage is enabled. Shared capacity still applies."},used_bytes:integer(),reserved_bytes:integer(),pending:integer(),public_base_url:optional(httpLink)}),
  FileMeta:object({mime:text(80,1),bytes:integer(1,1073741824),sha256:{...text(64,64),pattern:"^[0-9a-f]{64}$"},
    width:integer(0,8192),height:integer(0,8192),duration_ms:integer(0,3600000)},["mime","bytes","sha256"]),
  Upload:{...object({purpose:mediaPurpose,channel:optional(instance),primary:ref("FileMeta"),variant:optional(ref("FileMeta"))},["purpose","primary"]),
    description:"One reservation covers all parts. For channel images and videos include the current channel instance. Image requires a thumbnail, video a poster. Avatar and cosmetic require a static primary and accept one matching animation. No file bytes, keys or URLs."},
  PutGrant:object({kind:part,url:{type:"string",format:"uri",description:"Sensitive one-use destination. Never log it. PUT directly without Authorization or redirects."},
    headers:object({"content-length":text(),"content-type":text(),"if-none-match":enumeration("*"),"x-amz-checksum-sha256":text(44,44)})}),
  UploadTicket:object({id,expires_at:stamp,confirm_until:stamp,uploads:list(ref("PutGrant"),2,1)}),
  MediaObject:object({kind:part,key,metadata:ref("FileMeta")}),
  Media:object({id,purpose:enumeration(...mediaPurpose.enum,"file"),objects:list(ref("MediaObject"),2,1),public_base_url:httpLink,confirmed_at:stamp}),
  Avatar:object({upload_id:id}),
  Asset:object({id,revision:id,asset:visual,static_file:optional(ref("FileMeta")),
    resources:{type:"object",additionalProperties:ref("FileMeta"),maxProperties:10,
      description:"Confirmed files bound to this public visual, including its animation, frame layers or bubble corner. The static_file field is retained for older clients. Unmanaged paths have no download metadata."},
    cosmetic:{...optional(object({id,kind,revision:id,description:text(512),style:ref("Style")})),
      description:"Only active catalog items include a style. No ownership or user information is returned."}}),
  MediaList:object({totals:object({used_bytes:integer(),reserved_bytes:integer(),awaiting_cleanup:integer(),user_quota_bytes:{...optional(integer()),description:"Null when disabled. Zero means no personal quota."},total_quota_bytes:optional(integer())}),
    items:list(object({id,owner:id,state:enumeration("pending","publishing","confirmed","expired","removed"),
    bytes:id,purpose:enumeration(...mediaPurpose.enum,"file"),created_at:stamp,confirmed_at:optional(stamp),cleanup_pending:flag}),100)}),
  CreateChannel:object({name:text(48,1),forum:flag},["name"]),
  ChannelJob:object({id,action:enumeration("create","archive"),instance,state:enumeration("pending","applied","rejected","expired")}),
  ChannelProfile:object({revision:id,nickname:text(48),avatar:emoji,announcement:text(512),description:text(1024),mode:enumeration(...mode.enum,"direct")}),
  Channel:object({id:channelNumber,instance,profile:ref("ChannelProfile")}),
  Section:object({title:text(48,1),channels:{...list(instance),uniqueItems:true}}),
  Layout:{...object({revision:id,default_channel:optional(instance),sections:list(ref("Section"),64)}),
    description:"Ordered headings cannot be entered. Only real channels can be selected as the voice default. Unlisted channels retain native order."},
  Directory:object(directory),
  LinkQuality:{...object({grade:enumeration("good","fair","poor"),transport:enumeration("udp","tls"),rtt_ms:integer(0,10000),loss_per_mille:optional(integer(0,1000)),late_per_mille:optional(integer(0,1000))}),description:"Recent client-reported RTT and server-observed uplink rates per thousand packets. No sample is shown while unknown. Rates are null on TLS and sparse UDP traffic."},
  Portrait:{...object({avatar_asset_id:optional(id),equipment:object({avatar:equip(false).properties.avatar,avatar_frame:equip(false).properties.avatar_frame},[])}),
    description:"Visible portrait only. Worn avatar takes precedence over a selected upload. No private grant details."},
  Preview:object({peer_id:id,portrait:ref("Portrait"),can_join:flag,can_browse:flag,announcement:text(512),description:text(1024),
    members:list(object({id,nickname:text(48),platform:publicPlatform,quality:ref("LinkQuality"),portrait:ref("Portrait"),managed_mute:{...flag,description:"Only sent to authorized moderators. True if restricted by an administrator, independent of local mute."}},fields("id nickname"))),
    latest:text(),latest_id:integer(),latest_at:stamp,latest_by:text(48),unread:integer(0,100),mentions:integer(),mention_topic:optional(id)},fields("can_join can_browse announcement description members latest latest_id latest_at latest_by unread mentions mention_topic")),
  Direct:object({room:listing,preview:ref("Preview")}),
  Community:object({...directory,previews:{type:"object",propertyNames:instance,additionalProperties:ref("Preview")},direct:list(ref("Direct"))},fields("layout channels previews")),
  Mention:{oneOf:[object({kind:enumeration("member","role"),id}),object({kind:{const:"everyone"}})]},
  Targets:list(object({name:text(48),target:ref("Mention"),portrait:ref("Portrait")},fields("name target")),45),
  Topic:object({id,title:text(96,1),tags:list(text(24,1),6),summary:text(),author:id,nickname:text(48),created_at:stamp,
    last_active:stamp,last_message:id,replies:integer(),pinned:flag,locked:flag,archived:flag}),
  NewTopic:{...object({title:text(96,1),tags:list(text(24,1),6),post:optional(ref("SendMessage")),source:optional(id)},["title"]),
    description:"A new forum post requires post. A thread on an existing channel message requires source. Supply exactly one."},
  TopicSettings:{...object({pinned:flag,locked:flag,archived:flag},[]),minProperties:1},
  Card:object({title:text(96,1),icon:emoji,fields:list(object({label:text(48,1),value:text(256,1)}),8),url:optional(httpLink)},["title"]),
  InteractiveCardV1:{...object({app_id:text(),card:ref("Card"),actions:list(object({action_id:text(),label:text()}))}),
    description:"Reserved extension type. Rejected by member message endpoints."},
  JukeboxCommandV1:{oneOf:[object({op:{const:"enqueue"},track_id:text()}),object({op:enumeration("remove","vote_skip"),queue_id:text()}),
    object({op:enumeration("pause","resume")})],description:"Reserved for a future voice-channel application. No HTTP endpoint is active."},
  NowPlayingV1:object({instance,revision:id,queue_id:text(),title:text(),requested_by:id,position_ms:integer(),paused:flag}),
  Attachment:{oneOf:[object({kind:enumeration("image","video"),upload_id:id}),object({kind:enumeration("external_image","external_video"),url:httpLink})],
    description:"Forwarding requires current access to a source message and upload access in the target room. External URLs are never proxied. Omit attachments on edit to retain the current list."},
  Draft:object(draft,["text"]),
  SendMessage:object({nonce:{...text(64,16),pattern:"^[A-Za-z0-9_-]+$"},reply_to:optional(id),body:ref("Draft")},["nonce","body"]),
  Run:object({text:text(),bold:flag,italic:flag,strike:flag,code:flag,quote:flag,url:httpLink,mention:ref("Mention")},["text"]),
  ImageSize:object({upload_id:id,width:integer(1,8192),height:integer(1,8192)}),
  Content:object({...draft,card:optional(ref("Card")),runs:list(ref("Run"),192),
    image_sizes:{...list(ref("ImageSize"),4),readOnly:true,description:"Confirmed image pixel dimensions keyed by upload_id. Reserve width / height before loading thumbnails. Absent for old servers and non-image attachments."}},
    fields("text attachments card runs")),
  Message:object({id,author:id,platform:publicPlatform,profile_revision:id,nickname:text(48),equipment:equip(false),avatar_asset_id:optional(id),created_at:stamp,edited_at:optional(stamp),
    content:optional(ref("Content")),quote:optional(object({id,nickname:text(48),summary:optional(text())})),pinned:flag,floor:id},fields("id author profile_revision nickname equipment avatar_asset_id created_at edited_at content quote pinned")),
  ChannelState:object({channel:ref("Channel"),access:object({send:flag,create_topic:flag,upload:flag,pin:flag,moderate:flag,configure:flag}),
    revision:id,messages:list(ref("Message"),32),pins:list(ref("Message"),12),before:optional(id),delta:flag,topics:list(ref("Topic"),32),topic:optional(ref("Topic")),more_topics:optional(id),peer_read:id,opener:ref("Message")},fields("channel access revision messages pins before delta topics topic more_topics")),
  Ok:object({ok:{const:true}}),Error:object({error:text()}),Id:object({id}),
  Device:object(device,[]),
  Register:object({...newLogin,invite_code:code},fields("username password invite_code")),
  Login:object({...newLogin,admin_console:{...flag,description:"Verify management permissions before issuing a non-renewable browser session. Incompatible with remember."}},fields("username password")),
  Change:object({current_password:password,new_password:password}),
  Reset:object({reset_code:code,new_password:password}),
  Resume:object({device:ref("Device"),active_token:optional({...token,writeOnly:true})},["device"]),
  Session:object({user:ref("Profile"),token,resume_token:optional(token),resume_until:optional(stamp),session_id:token,device_id:device.device_id,expires_at:stamp,expiresAt:stamp}),
  Sessions:object({sessions:list(object({id:token,...savedDevice,created_at:stamp,expires_at:stamp,current:flag}),8)}),
  Profile:object({...account,bio:text(512),profile_revision:id,role:enumeration("admin","user"),
    permissions:mask,roles:list(id),equipment:ref("Equipment"),avatar_asset_id:optional(id)}),
  Me:object({user:ref("Profile")}),
  EditProfile:{...object({nickname:text(48,1),bio:text(512)},[]),minProperties:1},
  Connection:object({id,at:stamp,source:enumeration("register","login","voice","ws"),device_id:optional(text(96)),
    ip:{oneOf:[{type:"string",format:"ipv4"},{type:"string",format:"ipv6"}]},region:optional(text()),database_version:optional(text())}),
  Connections:object({connections:list(ref("Connection"),100),attribution:text(),source_url:text()}),
  Members:object({ids:list(id,100,1)}),
  MemberCards:object({members:list(object({id,nickname:text(48),level:integer(),profile_revision:id,
    location:optional(object({country_code:text(2,2),flag:text(),area:text(),label:text()})),equipment:equip(false),avatar_asset_id:optional(id)}),100),attribution:text(),source_url:text()}),
  IssueVoice:{...object({server:integer(1,4294967295),instance,takeover:flag},[]),
    description:"With an instance, require this exact voice room. An active call on another device returns 409 voice_in_use. Only after member confirmation, request a fresh ticket with takeover=true. A later change of active device invalidates this handoff."},
  VoiceTicket:object({ticket:{...text(),pattern:"^rble-v1:[A-Za-z0-9_-]{43}$"},server:id,expires_at:stamp}),
  WebTicket:object({ticket:token,expires_at:stamp}),
  Event:object({cursor:id,event_id:token,schema_version:id,type:text(),occurred_at:stamp,aggregate_type:text(),
    aggregate_id:integer(),aggregate_revision:id,payload:{type:"object"}}),
  Equipment:equip(true),
  Loadout:object({grant_ids:{...list(id,37),uniqueItems:true}}),
  Equipped:object({equipment:ref("Equipment")}),
  AssetDescriptor:{
    ...object({static_key:key,static_format:enumeration("webp","avif","png","jpeg"),
      animated_key:optional(key),animated_format:optional(enumeration("rive","dotlottie","animated_webp","animated_avif","hevc_alpha","webm_alpha")),
      width:integer(1,8192),height:integer(1,8192),render:ref("Render")},fields("static_key static_format width height")),
    description:"At most 16,777,216 pixels. Static and animated object keys must differ. Always display static_key first and in game mode.",
    oneOf:[
      {properties:{animated_key:{type:"null"},animated_format:{type:"null"}}},
      {required:fields("animated_key animated_format"),properties:{animated_key:{type:"string"},animated_format:{type:"string"}}}
    ]
  },
  Render:object({duration_ms:optional(integer(1,120000)),looping:flag,opacity:optional(num(0,1)),scale:optional(num(0.05,8)),
    offset_x:optional(num(-4096,4096)),offset_y:optional(num(-4096,4096)),anchor:optional(list(num(0,1),2,2))},[]),
  Style:{...object(style,[]),description:"Insets are source pixels and fallback padding uses logical units, both ordered [top,right,bottom,left]. Opposite insets must sum to less than the corresponding dimension. Fix the four corners at template scale for every message. Extend edges along one axis and the center along both. text_box determines the text origin independently of insets. For incoming messages mirror only the artwork, corner ornament and left/right margins. Layers apply only to avatar frames. Only titles with text accept background_color (#RRGGBB or #RRGGBBAA)."},
  Cosmetic:{...object(cosmetics,fields("kind name")),
    allOf:[
      {if:{properties:{kind:{const:"title"}}},then:{anyOf:[{required:["style"],properties:{style:{required:["text"],properties:{text:text(64,1)}}}},{required:["asset"],properties:{asset:ref("AssetDescriptor")}}]},
        else:{required:["asset"],properties:{asset:ref("AssetDescriptor")}}},
      {if:{required:["style"],properties:{style:{required:["background_color"],properties:{background_color:color}}}},then:{properties:{kind:{const:"title"},style:{required:["text"],properties:{text:text(64,1)}}}}},
      {if:{required:["style"],properties:{style:{required:["text_box"],properties:{text_box:{type:"object"}}}}},then:{properties:{kind:{const:"chat_bubble"}}}},
      {if:{properties:{kind:{const:"chat_bubble"}}},then:{required:["style"],properties:{style:{required:fields("insets padding text_color link_color"),properties:{insets:{type:"array"},padding:{type:"array"},text_color:color,link_color:color}}}}}
    ]
  },
  Catalog:object({items:list(object({id,...cosmetics,asset_id:id,revision:id}),100)}),
  GrantInput:object({cosmetic_id:id,expires_at:optional(stamp)},["cosmetic_id"]),
  Grant:object({grant_id:id,cosmetic_id:id,source:enumeration("admin","level","plugin"),granted_at:stamp,expires_at:optional(stamp),
    kind,name:text(64),asset_id:id,revision:id,text_only:flag,role_bound:flag,
    label:text(64),color:optional(color),background_color:optional(color),image_only:flag},fields("grant_id cosmetic_id source granted_at expires_at kind name asset_id revision text_only role_bound")),
  RoleGrants:object({
    roles:list(object({id,name:text(48),members:integer()})),
    grants:list(object({id,role_id:id,cosmetic_id:id,name:text(64),expires_at:optional(stamp)}))
  }),
  Distribution:object({role_id:id,cosmetic_id:id,mode:enumeration("bind","individual"),expires_at:optional(stamp)},fields("role_id cosmetic_id mode")),
  Distributed:object({id:optional(id),affected:integer()}),
  Affected:object({affected:integer()}),
  RoleBatch:object({users:{...list(id,100,1),uniqueItems:true},add:{...list(id,16),uniqueItems:true},remove:{...list(id,16),uniqueItems:true}},["users"]),
  RoleChanges:object({affected:integer(),unchanged:integer()}),
  Inventory:object({grants:list(ref("Grant"),100),equipment:ref("Equipment")}),
  Account:object({...account,portrait:ref("Portrait"),ws_online:flag,voice_online:optional(flag),voice_muted:flag,can_voice_mute:flag,can_assign_roles:flag,metadata:meta,bio:text(512),roles:list(id),devices:list(object({...savedDevice,last_seen:stamp}),8)},
    [...Object.keys(account),"ws_online","voice_online"]),
  Users:object(listUsers),Admin:object({...listUsers,...invites,...audit}),
  VoiceMute:object({muted:flag}),
  VoiceDestinations:object({visit:text(64,64),source:instance,name:text(128),destinations:list(object({instance,name:text(128)}))}),
  VoiceMove:object({visit:text(64,64),instance}),
  EditAccount:object({level:integer(0,1000000),xp:integer(),metadata:meta},[]),
  Managed:{oneOf:[ref("Ok"),object({resetCode:token,expiresAt:stamp})]},
  RoleInput:object(role,fields("name priority permissions")),
  Roles:object({roles:list(object({...role,id,priority:integer(0,1000000),
    member_count:integer(),
    protected:{description:"Built-in identity. Assignment, name and priority are protected.",...flag},
    can_edit_permissions:{description:"Whether this actor may edit this role's permission bits. Owner is always false.",...flag}}))}),
  Override:object({scope:enumeration("server","group","channel","resource"),resource:integer(),subject:enumeration("user","role"),
    subject_id:id,allow:mask,deny:mask}),
  Overrides:object({overrides:list(object({id,scope:enumeration("server","group","channel","resource"),resource:integer(),subject:enumeration("user","role"),subject_id:id,allow:mask,deny:mask}),100)}),
  CreateInvite:object({label:text(50),code,max_uses:integer(1,1000),hours:integer(1,8760)},[]),
  CreatedInvite:object({id,code:text(128,8),maxUses:id,expiresAt:stamp}),
  Invite:object({id,label:text(50),source:enumeration("environment","admin"),maxUses:id,used:integer(),expiresAt:optional(stamp),revoked:flag,createdAt:stamp}),
  Invites:object(invites),
  Audit:object({id,at:stamp,actor:optional(id),action:text(),target:optional(integer()),request_id:text(),result:text()}),
  Audits:object(audit),
  ServerStatus:object({observed_at:stamp,uptime_seconds:integer(),schema:integer(),version:text(),
    voice_online:flag,voice_members:optional(integer()),members:integer(),messaging_members:integer(),voice_channels:integer(),
    forums:integer(),pending_jobs:integer(),media_configured:flag,region_version:optional(text())})
};

const paths: Record<string,Record<string,unknown>>={};
const json=(schema:Schema)=>({"application/json":{schema}});
const failure={description:"Request rejected. Only a fixed code is returned.",content:json(ref("Error"))};
function operation(method:string,route:string,summary:string,response:string,body?:string,privilege?:string,description?:string) {
  const path=route.startsWith("/")?route:"/api/v1/"+route;
  const publicRoute=["register","login","reset","/healthz","/readyz","/openapi.json"].includes(route);
  const bot=route.startsWith("bot/");
  const websocket=route==="ws"||route==="bot/ws";
  const created=method==="post"&&["register","admin/invites","media/uploads"].includes(route);
  const parameters:Schema[]=[];
  for(const [,name] of route.matchAll(/\{(\w+)\}/g)){
    const schema=name==="action"&&route.startsWith("admin/plugins")?enumeration("disable","enable","reload","uninstall"):name==="action"?enumeration("disable","enable","signout","reset","promote","demote"):
      name==="kind"?part:name==="channel"?channelNumber:name==="instance"?instance:route==="me/sessions/{id}"?token:id;
    parameters.push({name,in:"path",required:true,schema});
  }
  if(method==="get"&&["Users","Audits","Inventory","Catalog","Invites","Connections","Overrides","MediaList"].includes(response)){
    const order=["Users","Inventory","Catalog","Overrides","MediaList"].includes(response)?"greater than":"less than";
    parameters.push({name:"cursor",in:"query",description:"IDs "+order+" the last ID. Omit on first page.",schema:integer()},
      {name:"limit",in:"query",schema:{...integer(1,100),default:50}});
    if(response==="Users") parameters.push({name:"q",in:"query",schema:text(64)});
    if(response==="MediaList") parameters.push({name:"q",in:"query",description:"Exact owner account ID",schema:text(20)});
  }
  if(route==="client-config") parameters.push({name:"If-None-Match",in:"header",schema:text(),description:"Quoted checksum of the last validated snapshot for this account and device."});
  if(route==="community") parameters.push({name:"inbox",in:"query",schema:flag,description:"Include the authenticated member’s direct conversations."});
  if(response==="Targets") parameters.push({name:"instance",in:"query",schema:instance,description:"Omit for direct member search."},{name:"q",in:"query",schema:text(64)});
  if(response==="FilePage") parameters.push({name:"instance",in:"query",schema:instance,description:"Omit for the list of visible channel folders."},{name:"before",in:"query",schema:id});
  if(response==="Download") parameters.push({name:"offset",in:"query",required:true,schema:{...integer(),multipleOf:1048576}});
  if(route.startsWith("channels/{channel}"))parameters.push(
    {name:"instance",in:"query",description:"Bind the action to the selected immutable instance. A recycled channel ID fails with 409.",schema:instance});
  if(response==="ChannelState"||route.startsWith("channels/")&&route.includes("/messages")||route.includes("/read/"))parameters.push(
    {name:"topic",in:"query",description:"Read or reply inside a thread. Omit to read the list of forum posts.",schema:id});
  if(response==="ChannelState") parameters.push(
    {name:"topics_before",in:"query",description:"Continue the activity-ordered topic listing.",schema:id},
    {name:"before",in:"query",description:"Read messages older than this ID. Cannot be combined with since.",schema:id},
    {name:"since",in:"query",description:"Read changes since this channel revision. Replace state when delta is false.",schema:integer()});
  if(route==="bot/events")parameters.push({name:"cursor",in:"query",description:"Resume after this event cursor. Defaults to the last credential grant.",schema:integer()});
  if(websocket)parameters.push({name:"cursor",in:"query",description:"Resume after this event cursor. Omit for live only.",schema:integer()});
  if(route==="ws/tickets")parameters.push({name:"Origin",in:"header",required:true,schema:{type:"string",format:"uri"}});
  const success=websocket?{description:bot?"Bot WebSocket. Receive ready, then authorized event projections. Persist the last processed cursor and deduplicate by event_id. Close 4001 requires a new credential.":"Rble WebSocket. Receive ready, then account events and authorized channel invalidations. Refetch content over HTTPS. Reply to ping. Close 4001 revokes credentials, 1013 is transient."}:
    {description:"Success",content:json(response==="OpenAPI"?{type:"object"}:ref(response))};
  const section=bot?"Bots":route.startsWith("admin")?"Administration":route.startsWith("ws")?"Events":
    (route.startsWith("media")||route.startsWith("files"))?"Media":(route.startsWith("channels")||route.startsWith("community")||route.startsWith("direct/"))?"Channels":route.startsWith("voice")?"Voice":publicRoute&&route.startsWith("/")?"Service":"Identity";
  const operationId=method+route.split(/[/.{}-]/).filter(Boolean).map(word=>word[0].toUpperCase()+word.slice(1)).join("");
  (paths[path]??={})[method]={
    operationId,summary,description,tags:[section],parameters,security:publicRoute?[]:bot?[{botBearer:[]}]:websocket?[{bearer:[]},{webTicket:[]}]:[{bearer:[]}],
    ...(body?{requestBody:{required:true,content:json(ref(body))}}:{}),
    ...(privilege?{"x-rble-permission":privilege}:{}),
    responses:{[websocket?101:created?201:response==="ChannelJob"&&method==="post"?202:200]:success,...(route==="client-config"?{304:{description:"Authenticated snapshot unchanged. Reuse local settings."}}:{}),default:{$ref:"#/components/responses/Error"}}
  };
}
operation("get","/healthz","Process liveness","Ok");
operation("get","/readyz","Registry readiness","Ok");
operation("get","/openapi.json","Read the current OpenAPI document","OpenAPI");
operation("post","register","Consume an invitation and create a device session","Session","Register");
operation("post","login","Sign in on a device. Replaces the previous session for this device.","Session","Login");
operation("post","session/resume","Use the single-use device grant as Bearer. Rotate it on each renewal. Include active_token only when renewing the running app.","Session","Resume");
operation("post","logout","Revoke this session, including voice and WebSocket","Ok");
operation("post","password","Change password, revoke existing sessions and issue a fresh one","Session","Change");
operation("post","reset","Redeem an administrator-issued single-use password reset code","Ok","Reset");
operation("get","client-config","Resolve this session's presentation settings. ETag equals the quoted checksum.","ConfigSnapshot");
operation("get","admin/extensions","List eligible channels and permitted event kinds","ExtensionOptions",undefined,"PLUGINS_MANAGE or BOTS_MANAGE");
operation("get","admin/bots","List managed bots without tokens or digests","BotList",undefined,"BOTS_MANAGE");
operation("post","admin/bots","Issue one limited bot credential","BotSecret","BotCreate","BOTS_MANAGE and delegated permissions");
operation("post","admin/bots/{id}/rotate","Invalidate old token and connections, then restart the event boundary","BotSecret","BotRotate","BOTS_MANAGE and sponsor or owner");
operation("delete","admin/bots/{id}","Permanently revoke a bot","Ok",undefined,"BOTS_MANAGE and sponsor or owner");
operation("get","bot/me","Inspect the current bot identity and latest cursor","BotIdentity");
operation("get","bot/events","Read up to 32 scoped events. Advance cursor even on an empty page.","BotEventPage");
operation("get","bot/ws","Subscribe to the same authorized feed over WSS","Event");
operation("post","bot/messages","Send a channel message or a noninteractive notification card","Id","BotMessage","send_messages and send_cards for cards");
operation("get","admin/plugins","List plugin revisions, manifests, counters and recent error codes","PluginList",undefined,"PLUGINS_MANAGE");
operation("post","admin/plugins","Validate, compile, initialize and activate an ABI 1 module. JSON limit 1440 KiB.","PluginChange","PluginInstall","PLUGINS_MANAGE and delegated permissions");
operation("put","admin/plugins/{id}","Replace an owned plugin or reconfigure its installed binary. JSON limit 1440 KiB.","PluginChange","PluginReplace","PLUGINS_MANAGE and sponsor");
operation("post","admin/plugins/{id}/{action}","Change the lifecycle using its current revision","PluginChange","PluginRevision","PLUGINS_MANAGE and sponsor or owner");
operation("get","admin/releases","Read the latest verified announcement per track and recent revisions","ReleaseCatalog",undefined,"RELEASE_PUBLISH");
operation("post","admin/releases/preview","Fetch the pinned official channel and verify its Ed25519 signature without publishing","ReleasePreview","ReleaseTrack","RELEASE_PUBLISH");
operation("put","admin/releases","Recheck the signed channel and announce its digest atomically. Stale preview or revision returns 409.","ReleaseCatalog","ReleaseAnnouncement","RELEASE_PUBLISH");
operation("get","admin/config","Read active rules and recent revisions","ConfigDocument",undefined,"CONFIG_PUBLISH");
operation("put","admin/config","Publish rules atomically. Stale expected_revision returns 409.","ConfigDocument","ConfigDraft","CONFIG_PUBLISH");
operation("post","admin/config/preview","Preview saved or draft rules against a registered device without publishing","ConfigResult","ConfigPreview","CONFIG_PUBLISH. Other accounts also require MEMBERS_VIEW and USERS_MANAGE");
operation("post","admin/config/rollback","Republish an earlier configuration as a new revision. Revision zero resets all rules.","ConfigDocument","ConfigRestore","CONFIG_PUBLISH");
operation("get","me","Read the current account and effective appearance","Me");
operation("patch","me","Edit nickname or bio","Me","EditProfile");
operation("put","me/avatar","Select a confirmed personal avatar and unequip the gifted avatar","Me","Avatar","MEDIA_UPLOAD");
operation("delete","me/avatar","Clear the selected avatar without revoking ownership","Me");
operation("get","assets/{id}","Read the descriptor of a selected personal avatar or active cosmetic","Asset");
operation("get","me/sessions","List active device sessions","Sessions");
operation("delete","me/sessions","Sign out all devices","Ok");
operation("delete","me/sessions/{id}","Sign out one of your devices","Ok");
operation("get","me/connections","Read your private connection history","Connections");
operation("post","members/cards","Member cards with coarse location and public appearance, no raw IPs","MemberCards","Members");
operation("get","me/cosmetics","List valid cosmetic grants and selected items","Inventory");
operation("put","me/equipment","Atomically replace the ordered loadout. Up to 16 badges, 16 titles and one item per other slot. Titles and badges keep their respective input order.","Equipped","Loadout");
operation("get","cosmetics","Read the active appearance catalog","Catalog");
operation("get","files","List visible channel folders or a page of confirmed files","FilePage",undefined,"CHANNEL_VIEW + channel admission");
operation("post","files/uploads","Reserve a private binary upload or reuse a verified object","Reservation","FileRequest","FILES_UPLOAD in destination channel");
operation("delete","files/uploads/{id}","Cancel a pending file reservation","Id",undefined,"Reservation owner");
operation("delete","files/{id}","Remove one channel file link. Reclaim the object once unreferenced.","Id",undefined,"Uploader with FILES_UPLOAD or MEDIA_MANAGE");
operation("get","files/{id}/download","Recheck membership and issue one signed range for direct download","Download",undefined,"CHANNEL_VIEW + channel admission");
operation("post","media/prepare","Reuse matching personal media or sign a direct upload","Reservation","Upload","MEDIA_UPLOAD or purpose-specific publishing permission");
operation("get","media/{id}/parts/{kind}","Sign a range of an authorized private message attachment","Download");
operation("get","community/targets","Search active members or permitted mentions for the browsed room","Targets");
operation("put","direct/{member}","Open a private conversation with another active member","Direct");
operation("get","media","Read media availability, quota and current CDN base","MediaUsage");
operation("post","media/uploads","Reserve a media group and sign 180-second direct S3 PUTs","UploadTicket","Upload","MEDIA_UPLOAD or purpose-specific publishing permission");
operation("post","media/uploads/{id}/confirm","Check all parts with HEAD and promote them inside the bucket. Safe to repeat.","Media");
operation("get","media/{id}","Fetch confirmed metadata as the owner, a media moderator or a present reader of an attached post","Media");
operation("get","admin/media","List media records and cleanup status","MediaList",undefined,"MEDIA_MANAGE");
operation("delete","admin/media/{id}","Immediately withdraw media and queue storage cleanup","Id",undefined,"MEDIA_MANAGE");
operation("post","voice/tickets","Issue one 30-second, server-bound voice ticket","VoiceTicket","IssueVoice","VOICE_CONNECT");
operation("get","community","Read permitted channels, announcements, voice participants and unread badges without joining voice","Community",undefined,"CHANNEL_VIEW");
operation("get","channels","Read voice-compatible labels and visual sections","Directory",undefined,"CHANNEL_VIEW");
operation("get","channels/{channel}","Read messages, forum posts and pins. Native ACL guarded rooms require live admission.","ChannelState",undefined,"CHANNEL_VIEW");
operation("post","channels/{channel}/messages","Send Markdown or attachments, optionally in reply to a message in the same channel","Id","SendMessage","MESSAGES_SEND + native TextMessage when guarded");
operation("patch","channels/{channel}/messages/{id}","Edit your own message","Id","Draft","MESSAGES_SEND + native TextMessage when guarded");
operation("delete","channels/{channel}/messages/{id}","Withdraw a message and erase its public pin and quote excerpt","Id",undefined,"Author or MESSAGES_MODERATE");
operation("put","channels/{channel}/messages/{id}/pin","Pin publicly for this channel","Id",undefined,"MESSAGES_PIN");
operation("delete","channels/{channel}/messages/{id}/pin","Remove the channel pin","Id",undefined,"MESSAGES_PIN");
operation("post","channels/{channel}/topics","Start a forum post or a thread","Id","NewTopic","MESSAGES_SEND + THREADS_CREATE");
operation("patch","channels/{channel}/topics/{id}","Pin, lock or archive a topic","Id","TopicSettings","MESSAGES_PIN for pins, MESSAGES_MODERATE for lock and archive");
operation("put","channels/{channel}/read/{id}","Advance the account read marker monotonically","Ok",undefined,"CHANNEL_VIEW");
operation("post","admin/channels","Request a voice channel under the root or create a text-only forum","ChannelJob","CreateChannel","CHANNELS_MANAGE");
operation("post","admin/channels/{instance}/archive","Archive a non-default empty managed room. Retain its prior identity and history.","ChannelJob",undefined,"CHANNELS_MANAGE");
operation("get","admin/channels/jobs/{id}","Read the native voice server's acknowledgement","ChannelJob",undefined,"CHANNELS_MANAGE");
operation("get","admin/channels","List voice and forum instances and presentation order","Directory",undefined,"CHANNELS_MANAGE");
operation("get","admin/channels/{instance}","Read channel settings without reading messages","Channel",undefined,"CHANNELS_MANAGE");
operation("put","admin/channels/{instance}","Update the channel avatar, label, announcement, description and mode","Channel","ChannelProfile","CHANNELS_MANAGE");
operation("put","admin/channels/layout","Replace list sections and the preferred voice destination with revision checking","Layout","Layout","CHANNELS_MANAGE");
operation("get","ws","Upgrade with Bearer or the rble.v1 and rble.ticket.<ticket> subprotocols","Event");
operation("post","ws/tickets","Issue one 20-second browser ticket bound to the allowed Origin","WebTicket");
operation("get","admin","Read the first page of users, invites and audit","Admin",undefined,"MEMBERS_VIEW + INVITES_MANAGE + AUDIT_READ");
operation("get","admin/users","Search by login, nickname or ID. USERS_MANAGE also reveals metadata and devices.","Users",undefined,"MEMBERS_VIEW");
operation("patch","admin/users/{id}","Update level, XP or private metadata","Ok","EditAccount","USERS_MANAGE");
operation("get","admin/users/{id}/voice-move","Get the observed call and permitted voice destinations. The opaque visit becomes invalid if the call changes.","VoiceDestinations",undefined,"USERS_MANAGE");
operation("put","admin/users/{id}/voice-move","Move a connected subordinate and wait for native confirmation without changing local mute switches.","Ok","VoiceMove","USERS_MANAGE");
operation("put","admin/users/{id}/voice-mute","Mute a lower-ranked member on every device, or remove only that restriction. Never changes their local microphone.","Ok","VoiceMute","USERS_MANAGE");
operation("get","admin/users/{id}/connections","Audited access to another account's private IP history","Connections",undefined,"Owner + IP_HISTORY_VIEW");
operation("post","admin/users/{id}/{action}","Disable, enable, sign out, reset or change administrator status","Managed",undefined,"USERS_MANAGE or Owner for promote/demote");
operation("get","admin/roles","List roles and decimal permission masks","Roles",undefined,"ROLES_MANAGE");
operation("post","admin/roles/batch","Atomically add or remove up to 16 distinct custom roles for 1–100 members. Only changed accounts are signed out.","RoleChanges","RoleBatch","ROLES_MANAGE");
operation("delete","admin/roles/{id}","Delete a subordinate custom role, its memberships, overrides and dependent cosmetic grants. Keep personal grants and accounts.","Affected",undefined,"ROLES_MANAGE");
operation("get","admin/role-grants","List eligible groups, active member counts and current cosmetic bindings.","RoleGrants",undefined,"COSMETICS_GRANT");
operation("post","admin/role-grants","Bind to the role, including future entrants, or distribute independent personal grants to current active members.","Distributed","Distribution","COSMETICS_GRANT");
operation("delete","admin/role-grants/{id}","Remove only the grants issued by a specific binding.","Affected",undefined,"COSMETICS_GRANT");
operation("post","admin/roles","Create a subordinate role","Id","RoleInput","ROLES_MANAGE");
operation("put","admin/roles/{id}","Replace a subordinate role or, as Owner, edit default Member permissions","Id","RoleInput","ROLES_MANAGE",
  "Role 2 (Owner) is immutable. For role 1 (Member) only an actual Owner can replace permissions. Send the unchanged name, priority 0 and metadata. MEDIA_UPLOAD (bit 11) is included by default, FILES_UPLOAD (bit 23) is separate. No role can grant IP_HISTORY_VIEW.");
operation("put","admin/users/{id}/roles/{role}","Grant a role and revoke sessions","Ok",undefined,"ROLES_MANAGE");
operation("delete","admin/users/{id}/roles/{role}","Remove a role and revoke sessions","Ok",undefined,"ROLES_MANAGE");
operation("get","admin/overrides","List scoped overrides","Overrides",undefined,"ROLES_MANAGE");
operation("put","admin/overrides","Set scoped allow and deny masks. Zero both to clear the effect.","Ok","Override","ROLES_MANAGE",
  "Owner roles cannot be targeted. Only an actual Owner may create, replace or clear a rule for the default Member role.");
operation("get","admin/invites","List invite metadata without secrets","Invites",undefined,"INVITES_MANAGE");
operation("post","admin/invites","Create an invitation. The secret is returned only once.","CreatedInvite","CreateInvite","INVITES_MANAGE");
operation("post","admin/invites/{id}/revoke","Permanently revoke a non-bootstrap invitation","Ok",undefined,"INVITES_MANAGE");
operation("get","admin/status","Read service uptime, heartbeat, online counts and storage configuration status","ServerStatus",undefined,"STATUS_VIEW");
operation("get","admin/audit","Read the audit log from newest to oldest","Audits",undefined,"AUDIT_READ");
operation("get","admin/cosmetics","List the appearance catalog including inactive items","Catalog",undefined,"COSMETICS_MANAGE");
operation("post","admin/cosmetics","Create a cosmetic using object keys, or a text title without media","Id","Cosmetic","COSMETICS_MANAGE");
operation("put","admin/cosmetics/{id}","Replace an item of the same kind. Inactive items are unequipped.","Id","Cosmetic","COSMETICS_MANAGE");
operation("get","admin/users/{id}/grants","Read a member's active inventory","Inventory",undefined,"COSMETICS_GRANT");
operation("post","admin/users/{id}/grants","Grant a cosmetic, optionally until an expiry time","Id","GrantInput","COSMETICS_GRANT");
operation("delete","admin/grants/{id}","Revoke a personal grant. Keep the worn item if another valid grant covers it.","Ok",undefined,"COSMETICS_GRANT");

const doc={
  openapi:"3.1.0",info:{title:"Rble Community API",version:"0.5.0",
    description:"HTTPS, UTF-8 JSON, 32 KiB request bodies except for plugin installation and replacement. Times are UTC Unix seconds. Supply Authorization on each request. Never place secrets in URLs. Native voice uses TCP and UDP on 64738."},
  servers:[{url:"/"}],paths,
  components:{securitySchemes:{
    botBearer:{type:"http",scheme:"bearer",bearerFormat:"dedicated Rble bot credential",description:"Bot requests only. Authorization header required even on WSS. No query credentials."},
    bearer:{type:"http",scheme:"bearer",bearerFormat:"opaque"},
    webTicket:{type:"apiKey",in:"header",name:"Sec-WebSocket-Protocol",description:"rble.v1, rble.ticket.<one-time ticket>. Only rble.v1 is echoed."}
  },schemas,responses:{Error:failure}}
};
const serialized=JSON.stringify(doc,null,2)+"\n";
const output=resolve(import.meta.dir,"../accounts/openapi.json");
const ids=new Set<string>();
for (const group of Object.values(paths)) for(const op of Object.values(group) as {operationId:string}[]) {
  assert(!ids.has(op.operationId),"Duplicate operation " + op.operationId);
  ids.add(op.operationId);
}
for (const [,name] of serialized.matchAll(/"#\/components\/schemas\/([^"]+)"/g)) assert(schemas[name],"Undefined schema "+name);
if(process.argv.includes("--check")) {
  assert(readFileSync(output,"utf8")===serialized,"Run bun ops/openapi.ts to regenerate");
} else writeFileSync(output,serialized);
console.log(ids.size+" operations, "+Object.keys(schemas).length+" schemas");
