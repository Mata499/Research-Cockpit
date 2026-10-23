CREATE VIRTUAL TABLE IF NOT EXISTS global_search_v2 USING fts5(
  entity_type UNINDEXED,
  entity_id UNINDEXED,
  parent_id UNINDEXED,
  title,
  subtitle,
  body,
  action_path UNINDEXED,
  tokenize = 'trigram',
  prefix = '2 3 4'
);

DELETE FROM global_search_v2;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'project',id,'',name,'科研项目',description || ' ' || goal,'/projects/' || id FROM projects;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'task',id,project_id,title,'科研任务',description,
       '/projects/' || project_id || '?tab=tasks&task=' || id
FROM tasks;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'experiment',id,project_id,title,'实验记录',summary || ' ' || content_markdown,
       '/projects/' || project_id || '?tab=experiments&experiment=' || id
FROM experiments;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'project_file',id,project_id,display_name,'科研项目文件 · ' || relative_path,relative_path,
       '/projects/' || project_id || '?tab=files&category=' || category ||
       CASE WHEN folder_id IS NULL THEN '' ELSE '&folder=' || folder_id END ||
       '&file=' || id
FROM managed_files;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'literature',id,'',title,
       trim(COALESCE(first_author,'') || CASE WHEN year IS NULL THEN '' ELSE ' · ' || CAST(year AS TEXT) END ||
            CASE WHEN journal='' THEN '' ELSE ' · ' || journal END),
       COALESCE(authors,'') || ' ' || COALESCE(author_details,'') || ' ' || COALESCE(doi,'') || ' ' ||
       COALESCE(abstract_text,'') || ' ' || COALESCE(keywords,'') || ' ' || COALESCE(note,''),
       '/knowledge/' || id || '/read'
FROM literature;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'pdf_text',p.literature_id || ':' || CAST(p.page_number AS TEXT),p.literature_id,
       l.title || ' · 第 ' || p.page_number || ' 页','PDF 全文',p.content,
       '/knowledge/' || p.literature_id || '/read?page=' || p.page_number
FROM pdf_page_text_cache p
JOIN literature l ON l.id=p.literature_id
WHERE trim(p.content)<>'';

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'pdf_annotation',a.id,a.literature_id,
       CASE
         WHEN trim(a.selected_text)<>'' THEN substr(replace(replace(a.selected_text,char(10),' '),char(13),' '),1,120)
         WHEN trim(a.content)<>'' THEN substr(replace(replace(a.content,char(10),' '),char(13),' '),1,120)
         ELSE l.title || ' · 第 ' || a.page_number || ' 页批注'
       END,
       l.title || ' · 第 ' || a.page_number || ' 页 · ' ||
       CASE a.annotation_type WHEN 'highlight' THEN '高亮' WHEN 'quote' THEN '摘录' ELSE '阅读笔记' END,
       a.selected_text || ' ' || a.content,
       '/knowledge/' || a.literature_id || '/read?annotation=' || a.id
FROM literature_annotations a
JOIN literature l ON l.id=a.literature_id;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'knowledge_card',k.id,COALESCE(k.source_literature_id,''),k.title,
       CASE WHEN l.title IS NULL THEN '独立知识卡片' ELSE '知识卡片 · ' || l.title END,
       k.summary || ' ' || k.content,
       '/knowledge?card=' || k.id
FROM knowledge_cards k
LEFT JOIN literature l ON l.id=k.source_literature_id;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'personal_file',id,COALESCE(folder_id,''),display_name,'个人文件 · ' || relative_path,relative_path,
       '/personal-files?' || CASE WHEN folder_id IS NULL THEN '' ELSE 'folder=' || folder_id || '&' END || 'file=' || id
FROM personal_files;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'competition',id,'',name,'竞赛项目','', '/competitions?competition=' || id
FROM project_competitions;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'competition_file',id,competition_id,display_name,
       CASE file_role WHEN 'certificate' THEN '竞赛证书' ELSE '竞赛代码' END || ' · ' || relative_path,
       relative_path,
       '/competitions?competition=' || competition_id || '&role=' || file_role ||
       CASE WHEN folder_id IS NULL THEN '' ELSE '&folder=' || folder_id END || '&file=' || id
FROM competition_files;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'mail_message',id,account_id,CASE WHEN trim(subject)='' THEN '(无主题)' ELSE subject END,
       trim(COALESCE(sender_name,'') || CASE WHEN sender_email='' THEN '' ELSE ' · ' || sender_email END),
       preview || ' ' || text_body,
       '/mail?message=' || id
FROM mail_messages
WHERE remote_deleted=0;

INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
SELECT 'quick_capture',id,'',
       CASE
         WHEN length(trim(content))<=80 THEN trim(content)
         ELSE substr(trim(content),1,80) || '…'
       END,
       '快速记录 · ' || category,content,'/quick-captures?capture=' || id
FROM quick_captures;

DROP TRIGGER IF EXISTS search_v2_projects_insert;
DROP TRIGGER IF EXISTS search_v2_projects_update;
DROP TRIGGER IF EXISTS search_v2_projects_delete;
CREATE TRIGGER search_v2_projects_insert AFTER INSERT ON projects BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('project',new.id,'',new.name,'科研项目',new.description || ' ' || new.goal,'/projects/' || new.id);
END;
CREATE TRIGGER search_v2_projects_update AFTER UPDATE OF name,description,goal ON projects BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='project' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('project',new.id,'',new.name,'科研项目',new.description || ' ' || new.goal,'/projects/' || new.id);
END;
CREATE TRIGGER search_v2_projects_delete AFTER DELETE ON projects BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='project' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_tasks_insert;
DROP TRIGGER IF EXISTS search_v2_tasks_update;
DROP TRIGGER IF EXISTS search_v2_tasks_delete;
CREATE TRIGGER search_v2_tasks_insert AFTER INSERT ON tasks BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('task',new.id,new.project_id,new.title,'科研任务',new.description,
         '/projects/' || new.project_id || '?tab=tasks&task=' || new.id);
END;
CREATE TRIGGER search_v2_tasks_update AFTER UPDATE OF project_id,title,description ON tasks BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='task' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('task',new.id,new.project_id,new.title,'科研任务',new.description,
         '/projects/' || new.project_id || '?tab=tasks&task=' || new.id);
END;
CREATE TRIGGER search_v2_tasks_delete AFTER DELETE ON tasks BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='task' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_experiments_insert;
DROP TRIGGER IF EXISTS search_v2_experiments_update;
DROP TRIGGER IF EXISTS search_v2_experiments_delete;
CREATE TRIGGER search_v2_experiments_insert AFTER INSERT ON experiments BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('experiment',new.id,new.project_id,new.title,'实验记录',new.summary || ' ' || new.content_markdown,
         '/projects/' || new.project_id || '?tab=experiments&experiment=' || new.id);
END;
CREATE TRIGGER search_v2_experiments_update AFTER UPDATE OF project_id,title,summary,content_markdown ON experiments BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='experiment' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('experiment',new.id,new.project_id,new.title,'实验记录',new.summary || ' ' || new.content_markdown,
         '/projects/' || new.project_id || '?tab=experiments&experiment=' || new.id);
END;
CREATE TRIGGER search_v2_experiments_delete AFTER DELETE ON experiments BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='experiment' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_managed_files_insert;
DROP TRIGGER IF EXISTS search_v2_managed_files_update;
DROP TRIGGER IF EXISTS search_v2_managed_files_delete;
CREATE TRIGGER search_v2_managed_files_insert AFTER INSERT ON managed_files BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('project_file',new.id,new.project_id,new.display_name,'科研项目文件 · ' || new.relative_path,new.relative_path,
         '/projects/' || new.project_id || '?tab=files&category=' || new.category ||
         CASE WHEN new.folder_id IS NULL THEN '' ELSE '&folder=' || new.folder_id END || '&file=' || new.id);
END;
CREATE TRIGGER search_v2_managed_files_update AFTER UPDATE OF project_id,category,folder_id,display_name,relative_path ON managed_files BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='project_file' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('project_file',new.id,new.project_id,new.display_name,'科研项目文件 · ' || new.relative_path,new.relative_path,
         '/projects/' || new.project_id || '?tab=files&category=' || new.category ||
         CASE WHEN new.folder_id IS NULL THEN '' ELSE '&folder=' || new.folder_id END || '&file=' || new.id);
END;
CREATE TRIGGER search_v2_managed_files_delete AFTER DELETE ON managed_files BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='project_file' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_literature_insert;
DROP TRIGGER IF EXISTS search_v2_literature_update;
DROP TRIGGER IF EXISTS search_v2_literature_delete;
CREATE TRIGGER search_v2_literature_insert AFTER INSERT ON literature BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('literature',new.id,'',new.title,
         trim(COALESCE(new.first_author,'') || CASE WHEN new.year IS NULL THEN '' ELSE ' · ' || CAST(new.year AS TEXT) END ||
              CASE WHEN new.journal='' THEN '' ELSE ' · ' || new.journal END),
         COALESCE(new.authors,'') || ' ' || COALESCE(new.author_details,'') || ' ' || COALESCE(new.doi,'') || ' ' ||
         COALESCE(new.abstract_text,'') || ' ' || COALESCE(new.keywords,'') || ' ' || COALESCE(new.note,''),
         '/knowledge/' || new.id || '/read');
END;
CREATE TRIGGER search_v2_literature_update AFTER UPDATE OF title,first_author,year,journal,authors,author_details,doi,abstract_text,keywords,note ON literature BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='literature' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('literature',new.id,'',new.title,
         trim(COALESCE(new.first_author,'') || CASE WHEN new.year IS NULL THEN '' ELSE ' · ' || CAST(new.year AS TEXT) END ||
              CASE WHEN new.journal='' THEN '' ELSE ' · ' || new.journal END),
         COALESCE(new.authors,'') || ' ' || COALESCE(new.author_details,'') || ' ' || COALESCE(new.doi,'') || ' ' ||
         COALESCE(new.abstract_text,'') || ' ' || COALESCE(new.keywords,'') || ' ' || COALESCE(new.note,''),
         '/knowledge/' || new.id || '/read');
  DELETE FROM global_search_v2 WHERE entity_type='pdf_text' AND parent_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'pdf_text',p.literature_id || ':' || CAST(p.page_number AS TEXT),p.literature_id,
         new.title || ' · 第 ' || p.page_number || ' 页','PDF 全文',p.content,
         '/knowledge/' || p.literature_id || '/read?page=' || p.page_number
  FROM pdf_page_text_cache p WHERE p.literature_id=new.id AND trim(p.content)<>'';
  DELETE FROM global_search_v2 WHERE entity_type='pdf_annotation' AND parent_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'pdf_annotation',a.id,a.literature_id,
         CASE
           WHEN trim(a.selected_text)<>'' THEN substr(replace(replace(a.selected_text,char(10),' '),char(13),' '),1,120)
           WHEN trim(a.content)<>'' THEN substr(replace(replace(a.content,char(10),' '),char(13),' '),1,120)
           ELSE new.title || ' · 第 ' || a.page_number || ' 页批注'
         END,
         new.title || ' · 第 ' || a.page_number || ' 页 · ' ||
         CASE a.annotation_type WHEN 'highlight' THEN '高亮' WHEN 'quote' THEN '摘录' ELSE '阅读笔记' END,
         a.selected_text || ' ' || a.content,
         '/knowledge/' || a.literature_id || '/read?annotation=' || a.id
  FROM literature_annotations a WHERE a.literature_id=new.id;
END;
CREATE TRIGGER search_v2_literature_delete AFTER DELETE ON literature BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='literature' AND entity_id=old.id;
  DELETE FROM global_search_v2 WHERE parent_id=old.id AND entity_type IN ('pdf_text','pdf_annotation');
END;

DROP TRIGGER IF EXISTS search_v2_pdf_text_insert;
DROP TRIGGER IF EXISTS search_v2_pdf_text_update;
DROP TRIGGER IF EXISTS search_v2_pdf_text_delete;
CREATE TRIGGER search_v2_pdf_text_insert AFTER INSERT ON pdf_page_text_cache WHEN trim(new.content)<>'' BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'pdf_text',new.literature_id || ':' || CAST(new.page_number AS TEXT),new.literature_id,
         l.title || ' · 第 ' || new.page_number || ' 页','PDF 全文',new.content,
         '/knowledge/' || new.literature_id || '/read?page=' || new.page_number
  FROM literature l WHERE l.id=new.literature_id;
END;
CREATE TRIGGER search_v2_pdf_text_update AFTER UPDATE OF content,page_number,literature_id ON pdf_page_text_cache BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='pdf_text' AND entity_id=(old.literature_id || ':' || CAST(old.page_number AS TEXT));
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'pdf_text',new.literature_id || ':' || CAST(new.page_number AS TEXT),new.literature_id,
         l.title || ' · 第 ' || new.page_number || ' 页','PDF 全文',new.content,
         '/knowledge/' || new.literature_id || '/read?page=' || new.page_number
  FROM literature l WHERE l.id=new.literature_id AND trim(new.content)<>'';
END;
CREATE TRIGGER search_v2_pdf_text_delete AFTER DELETE ON pdf_page_text_cache BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='pdf_text' AND entity_id=(old.literature_id || ':' || CAST(old.page_number AS TEXT));
END;

DROP TRIGGER IF EXISTS search_v2_annotations_insert;
DROP TRIGGER IF EXISTS search_v2_annotations_update;
DROP TRIGGER IF EXISTS search_v2_annotations_delete;
CREATE TRIGGER search_v2_annotations_insert AFTER INSERT ON literature_annotations BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'pdf_annotation',new.id,new.literature_id,
         CASE
           WHEN trim(new.selected_text)<>'' THEN substr(replace(replace(new.selected_text,char(10),' '),char(13),' '),1,120)
           WHEN trim(new.content)<>'' THEN substr(replace(replace(new.content,char(10),' '),char(13),' '),1,120)
           ELSE l.title || ' · 第 ' || new.page_number || ' 页批注'
         END,
         l.title || ' · 第 ' || new.page_number || ' 页 · ' ||
         CASE new.annotation_type WHEN 'highlight' THEN '高亮' WHEN 'quote' THEN '摘录' ELSE '阅读笔记' END,
         new.selected_text || ' ' || new.content,
         '/knowledge/' || new.literature_id || '/read?annotation=' || new.id
  FROM literature l WHERE l.id=new.literature_id;
END;
CREATE TRIGGER search_v2_annotations_update AFTER UPDATE OF literature_id,page_number,annotation_type,selected_text,content ON literature_annotations BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='pdf_annotation' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'pdf_annotation',new.id,new.literature_id,
         CASE
           WHEN trim(new.selected_text)<>'' THEN substr(replace(replace(new.selected_text,char(10),' '),char(13),' '),1,120)
           WHEN trim(new.content)<>'' THEN substr(replace(replace(new.content,char(10),' '),char(13),' '),1,120)
           ELSE l.title || ' · 第 ' || new.page_number || ' 页批注'
         END,
         l.title || ' · 第 ' || new.page_number || ' 页 · ' ||
         CASE new.annotation_type WHEN 'highlight' THEN '高亮' WHEN 'quote' THEN '摘录' ELSE '阅读笔记' END,
         new.selected_text || ' ' || new.content,
         '/knowledge/' || new.literature_id || '/read?annotation=' || new.id
  FROM literature l WHERE l.id=new.literature_id;
END;
CREATE TRIGGER search_v2_annotations_delete AFTER DELETE ON literature_annotations BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='pdf_annotation' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_cards_insert;
DROP TRIGGER IF EXISTS search_v2_cards_update;
DROP TRIGGER IF EXISTS search_v2_cards_delete;
CREATE TRIGGER search_v2_cards_insert AFTER INSERT ON knowledge_cards BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'knowledge_card',new.id,COALESCE(new.source_literature_id,''),new.title,
         CASE WHEN l.title IS NULL THEN '独立知识卡片' ELSE '知识卡片 · ' || l.title END,
         new.summary || ' ' || new.content,'/knowledge?card=' || new.id
  FROM (SELECT 1) seed LEFT JOIN literature l ON l.id=new.source_literature_id;
END;
CREATE TRIGGER search_v2_cards_update AFTER UPDATE OF title,summary,content,source_literature_id ON knowledge_cards BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='knowledge_card' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'knowledge_card',new.id,COALESCE(new.source_literature_id,''),new.title,
         CASE WHEN l.title IS NULL THEN '独立知识卡片' ELSE '知识卡片 · ' || l.title END,
         new.summary || ' ' || new.content,'/knowledge?card=' || new.id
  FROM (SELECT 1) seed LEFT JOIN literature l ON l.id=new.source_literature_id;
END;
CREATE TRIGGER search_v2_cards_delete AFTER DELETE ON knowledge_cards BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='knowledge_card' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_personal_files_insert;
DROP TRIGGER IF EXISTS search_v2_personal_files_update;
DROP TRIGGER IF EXISTS search_v2_personal_files_delete;
CREATE TRIGGER search_v2_personal_files_insert AFTER INSERT ON personal_files BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('personal_file',new.id,COALESCE(new.folder_id,''),new.display_name,'个人文件 · ' || new.relative_path,new.relative_path,
         '/personal-files?' || CASE WHEN new.folder_id IS NULL THEN '' ELSE 'folder=' || new.folder_id || '&' END || 'file=' || new.id);
END;
CREATE TRIGGER search_v2_personal_files_update AFTER UPDATE OF folder_id,display_name,relative_path ON personal_files BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='personal_file' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('personal_file',new.id,COALESCE(new.folder_id,''),new.display_name,'个人文件 · ' || new.relative_path,new.relative_path,
         '/personal-files?' || CASE WHEN new.folder_id IS NULL THEN '' ELSE 'folder=' || new.folder_id || '&' END || 'file=' || new.id);
END;
CREATE TRIGGER search_v2_personal_files_delete AFTER DELETE ON personal_files BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='personal_file' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_competitions_insert;
DROP TRIGGER IF EXISTS search_v2_competitions_update;
DROP TRIGGER IF EXISTS search_v2_competitions_delete;
CREATE TRIGGER search_v2_competitions_insert AFTER INSERT ON project_competitions BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('competition',new.id,'',new.name,'竞赛项目','','/competitions?competition=' || new.id);
END;
CREATE TRIGGER search_v2_competitions_update AFTER UPDATE OF name ON project_competitions BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='competition' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('competition',new.id,'',new.name,'竞赛项目','','/competitions?competition=' || new.id);
END;
CREATE TRIGGER search_v2_competitions_delete AFTER DELETE ON project_competitions BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='competition' AND entity_id=old.id;
  DELETE FROM global_search_v2 WHERE entity_type='competition_file' AND parent_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_competition_files_insert;
DROP TRIGGER IF EXISTS search_v2_competition_files_update;
DROP TRIGGER IF EXISTS search_v2_competition_files_delete;
CREATE TRIGGER search_v2_competition_files_insert AFTER INSERT ON competition_files BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('competition_file',new.id,new.competition_id,new.display_name,
         CASE new.file_role WHEN 'certificate' THEN '竞赛证书' ELSE '竞赛代码' END || ' · ' || new.relative_path,
         new.relative_path,
         '/competitions?competition=' || new.competition_id || '&role=' || new.file_role ||
         CASE WHEN new.folder_id IS NULL THEN '' ELSE '&folder=' || new.folder_id END || '&file=' || new.id);
END;
CREATE TRIGGER search_v2_competition_files_update AFTER UPDATE OF competition_id,folder_id,file_role,display_name,relative_path ON competition_files BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='competition_file' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('competition_file',new.id,new.competition_id,new.display_name,
         CASE new.file_role WHEN 'certificate' THEN '竞赛证书' ELSE '竞赛代码' END || ' · ' || new.relative_path,
         new.relative_path,
         '/competitions?competition=' || new.competition_id || '&role=' || new.file_role ||
         CASE WHEN new.folder_id IS NULL THEN '' ELSE '&folder=' || new.folder_id END || '&file=' || new.id);
END;
CREATE TRIGGER search_v2_competition_files_delete AFTER DELETE ON competition_files BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='competition_file' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_mail_insert;
DROP TRIGGER IF EXISTS search_v2_mail_update;
DROP TRIGGER IF EXISTS search_v2_mail_delete;
CREATE TRIGGER search_v2_mail_insert AFTER INSERT ON mail_messages WHEN new.remote_deleted=0 BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('mail_message',new.id,new.account_id,CASE WHEN trim(new.subject)='' THEN '(无主题)' ELSE new.subject END,
         trim(COALESCE(new.sender_name,'') || CASE WHEN new.sender_email='' THEN '' ELSE ' · ' || new.sender_email END),
         new.preview || ' ' || new.text_body,'/mail?message=' || new.id);
END;
CREATE TRIGGER search_v2_mail_update AFTER UPDATE OF account_id,subject,sender_name,sender_email,preview,text_body,remote_deleted ON mail_messages BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='mail_message' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  SELECT 'mail_message',new.id,new.account_id,CASE WHEN trim(new.subject)='' THEN '(无主题)' ELSE new.subject END,
         trim(COALESCE(new.sender_name,'') || CASE WHEN new.sender_email='' THEN '' ELSE ' · ' || new.sender_email END),
         new.preview || ' ' || new.text_body,'/mail?message=' || new.id
  WHERE new.remote_deleted=0;
END;
CREATE TRIGGER search_v2_mail_delete AFTER DELETE ON mail_messages BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='mail_message' AND entity_id=old.id;
END;

DROP TRIGGER IF EXISTS search_v2_quick_insert;
DROP TRIGGER IF EXISTS search_v2_quick_update;
DROP TRIGGER IF EXISTS search_v2_quick_delete;
CREATE TRIGGER search_v2_quick_insert AFTER INSERT ON quick_captures BEGIN
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('quick_capture',new.id,'',
         CASE WHEN length(trim(new.content))<=80 THEN trim(new.content) ELSE substr(trim(new.content),1,80) || '…' END,
         '快速记录 · ' || new.category,new.content,'/quick-captures?capture=' || new.id);
END;
CREATE TRIGGER search_v2_quick_update AFTER UPDATE OF content,category ON quick_captures BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='quick_capture' AND entity_id=old.id;
  INSERT INTO global_search_v2(entity_type,entity_id,parent_id,title,subtitle,body,action_path)
  VALUES('quick_capture',new.id,'',
         CASE WHEN length(trim(new.content))<=80 THEN trim(new.content) ELSE substr(trim(new.content),1,80) || '…' END,
         '快速记录 · ' || new.category,new.content,'/quick-captures?capture=' || new.id);
END;
CREATE TRIGGER search_v2_quick_delete AFTER DELETE ON quick_captures BEGIN
  DELETE FROM global_search_v2 WHERE entity_type='quick_capture' AND entity_id=old.id;
END;

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(27, datetime('now'));
